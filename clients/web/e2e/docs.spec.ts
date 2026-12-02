import { randomUUID } from 'node:crypto'
import { expect, test, type Page } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const docsPath = base.replace(/\/$/, '') + '/w/test-workspace/docs'

async function openDocs(page: Page) {
  const entry = await page.goto(docsPath)
  expect(entry?.ok()).toBe(true)
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Documents', exact: true })).toBeVisible()
}

test('searches and edits a document, adds a comment, and downloads an attachment', async ({ page }, testInfo) => {
  await openDocs(page)
  if (testInfo.project.name === 'dark') await expect(page.locator('html')).toHaveClass('dark')
  else await expect(page.locator('html')).not.toHaveClass(/dark/)

  const search = page.getByPlaceholder('Search documents...')
  const tree = page.getByRole('complementary', { name: 'Document list' })
  await search.fill('lighthouse')
  await expect(tree.getByText('Docs Fixture', { exact: true })).toBeVisible()
  await search.clear()

  await page.getByRole('button', { name: 'Create document or folder' }).click()
  const created = page.waitForResponse(response => response.url().endsWith('/documents')
    && response.request().method() === 'POST' && response.status() === 201)
  await page.getByRole('menuitem', { name: 'New Document' }).click()
  const { id } = await (await created).json()
  const viewer = page.locator(`[data-document-id="${id}"]`)
  await viewer.getByRole('heading', { name: 'Untitled Document', exact: true }).dblclick()
  const title = `Docs Browser ${randomUUID().slice(0, 8)}`
  await viewer.getByPlaceholder('Untitled Document').fill(title)
  await viewer.getByPlaceholder('Untitled Document').press('Enter')
  await expect(viewer.getByRole('heading', { name: title })).toBeVisible()

  const editor = page.locator('.tiptap[contenteditable="true"]')
  await editor.fill('An autosaved document.')
  await expect(page.getByText('Saved', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Comments', exact: true }).last().click()
  await page.getByPlaceholder('Add a comment...').fill('Review this draft')
  await page.getByRole('button', { name: 'Add Comment', exact: true }).click()
  await expect(page.getByText('Review this draft', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Resolve', exact: true }).click()
  await expect(page.getByText('Resolved by Test Owner')).toBeVisible()
  await page.getByRole('button', { name: 'Close comments' }).click()

  await page.getByRole('button', { name: 'Attachments', exact: true }).click()
  const uploaded = page.waitForResponse(response => response.url().endsWith('/attachments')
    && response.request().method() === 'POST' && response.status() === 201)
  await page.locator('input[type="file"]').setInputFiles({
    name: 'fixture.txt', mimeType: 'text/plain', buffer: Buffer.from('Docs attachment fixture'),
  })
  await uploaded
  const link = page.getByRole('link', { name: 'fixture.txt' })
  await expect(link).toBeVisible()
  const download = page.waitForEvent('download')
  await page.getByRole('link', { name: 'Download' }).click()
  expect((await download).suggestedFilename()).toBe('fixture.txt')
  await page.getByRole('button', { name: 'Close attachments' }).click()

  await page.reload()
  await search.fill(title)
  await page.getByText(title, { exact: true }).first().click()
  await expect(editor).toContainText('An autosaved document.')
  await page.getByRole('button', { name: 'Document options' }).click()
  const deleted = page.waitForResponse(response => response.url().endsWith(`/documents/${id}`)
    && response.request().method() === 'DELETE' && response.status() === 204)
  page.once('dialog', dialog => dialog.accept())
  await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
  await deleted
  await expect(page.getByRole('heading', { name: title })).toHaveCount(0)
})

test('keeps the local draft and stops autosave when the server version changes', async ({ page }) => {
  await openDocs(page)
  const origin = new URL(page.url()).origin
  const headers = { Accept: 'application/json', Origin: origin }
  const cookie = (await page.context().cookies()).find(item => item.name === 'XSRF-TOKEN')
  expect(cookie).toBeDefined()
  const writeHeaders = { ...headers, 'X-XSRF-TOKEN': decodeURIComponent(cookie!.value) }
  const account = await (await page.request.get('/api/v1/me', { headers })).json()
  const workspace = account.memberships.find((item: { workspace: { slug: string } }) => item.workspace.slug === 'test-workspace').workspace.id
  const collection = `/api/v1/workspaces/${workspace}/documents`
  const title = `Conflict ${randomUUID().slice(0, 8)}`
  const created = await page.request.post(collection, { headers: writeHeaders, data: { title, content: 'Starting draft' } })
  expect(created.status()).toBe(201)
  const document = await created.json()
  const url = `${collection}/${document.id}`

  await page.reload()
  await page.getByPlaceholder('Search documents...').fill(title)
  await page.getByText(title, { exact: true }).first().click()
  const editor = page.locator('.tiptap[contenteditable="true"]')
  await expect(editor).toContainText('Starting draft')

  // Act as another editor through the same HTTP contract. This test runs
  // unchanged against a backend supplied by E2E_SEED_CMD.
  const newer = await page.request.patch(url, {
    headers: { ...writeHeaders, 'If-Match': created.headers().etag },
    data: { content: '<p>External edit</p>', content_format: 'html' },
  })
  expect(newer.ok()).toBe(true)
  const staleWrite = page.waitForResponse(response => response.url().endsWith(url) && response.request().method() === 'PATCH')
  await editor.fill('Unsaved local draft')
  expect((await staleWrite).status()).toBe(412)
  await expect(page.getByRole('status').filter({ hasText: 'Changed elsewhere' })).toBeVisible()
  await expect(editor).toContainText('Unsaved local draft')
  const persisted = await page.request.get(url, { headers })
  expect((await persisted.json()).content).toBe('<p>External edit</p>')
})

test('opens the mobile tree and compares a stored version', async ({ page }) => {
  await openDocs(page)
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: 'Docs', exact: true }).click()
  await page.getByRole('complementary', { name: 'Document list' }).getByText('Docs Fixture', { exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Docs Fixture', exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Document options' }).click()
  await page.getByRole('menuitem', { name: 'Version history', exact: true }).click()
  await page.getByRole('button', { name: 'Compare Versions', exact: true }).click()
  await expect(page.getByRole('dialog')).toBeVisible()
  await expect(page.getByText('The original lighthouse draft.')).toBeVisible()
})
