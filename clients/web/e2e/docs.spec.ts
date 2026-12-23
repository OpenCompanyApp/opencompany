import { randomUUID } from 'node:crypto'
import { expect, test, type Page } from './fixtures'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? '/').split('/').filter(Boolean).join('/')
const docsPath = base.replace(/\/$/, '') + '/w/test-workspace/docs'

async function openDocs(page: Page) {
  const entry = await page.goto(docsPath)
  expect(entry?.ok()).toBe(true)
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Documents', exact: true })).toBeVisible()
}

async function docsApi(page: Page) {
  const headers = { Accept: 'application/json', Origin: new URL(page.url()).origin }
  const cookie = (await page.context().cookies()).find(item => item.name === 'XSRF-TOKEN')
  expect(cookie).toBeDefined()
  const writeHeaders = { ...headers, 'X-XSRF-TOKEN': decodeURIComponent(cookie!.value) }
  const account = await (await page.request.get('/api/v1/me', { headers })).json()
  const workspace = account.memberships.find((item: { workspace: { slug: string } }) => item.workspace.slug === 'test-workspace').workspace.id

  return { headers, writeHeaders, collection: `/api/v1/workspaces/${workspace}/documents` }
}

async function openDocumentAfterReload(page: Page, title: string) {
  // Reload the tree so fixture writes made through page.request are visible.
  await page.reload()
  await page.getByRole('complementary', { name: 'Document list' }).getByText(title, { exact: true }).click()
}

test('searches, creates, and autosaves a document', async ({ page }, testInfo) => {
  await openDocs(page)
  if (testInfo.project.name === 'dark') await expect(page.locator('html')).toHaveClass('dark')
  else await expect(page.locator('html')).not.toHaveClass(/dark/)

  const search = page.getByPlaceholder('Search documents...')
  const tree = page.getByRole('complementary', { name: 'Document list' })
  await search.fill('lighthouse')
  // Creation uses the selected document's folder. The shared agent fixtures
  // can leave a system document selected by default, where creation is denied.
  await tree.getByText('Docs Fixture', { exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Docs Fixture', exact: true })).toBeVisible()
  await search.clear()

  await page.getByRole('button', { name: 'Create document or folder' }).click()
  const created = page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/documents')
    && response.request().method() === 'POST')
  await page.getByRole('menuitem', { name: 'New Document' }).click()
  const creation = await created
  expect(creation.status()).toBe(201)
  const { id } = await creation.json()
  const viewer = page.locator(`[data-document-id="${id}"]`)
  await viewer.getByRole('heading', { name: 'Untitled Document', exact: true }).dblclick()
  const title = `Docs Browser ${randomUUID().slice(0, 8)}`
  await viewer.getByPlaceholder('Untitled Document').fill(title)
  const renamed = page.waitForResponse(response => new URL(response.url()).pathname.endsWith(`/documents/${id}`)
    && response.request().method() === 'PATCH')
  await viewer.getByPlaceholder('Untitled Document').press('Enter')
  expect((await renamed).status()).toBe(200)
  await expect(viewer.getByRole('heading', { name: title })).toBeVisible()

  const editor = viewer.locator('.tiptap[contenteditable="true"]')
  const saved = page.waitForResponse(response => new URL(response.url()).pathname.endsWith(`/documents/${id}`)
    && response.request().method() === 'PATCH')
  await editor.fill('An autosaved document.')
  expect((await saved).status()).toBe(200)
  await expect(page.getByText('Saved', { exact: true })).toBeVisible()

  await openDocumentAfterReload(page, title)
  await expect(editor).toContainText('An autosaved document.')
})

test('asks for a name before it creates a folder', async ({ page }) => {
  await openDocs(page)
  const tree = page.getByRole('complementary', { name: 'Document list' })
  // A new folder goes next to the selected document.
  await tree.getByText('Docs Fixture', { exact: true }).click()
  await page.getByRole('button', { name: 'Create document or folder' }).click()
  await page.getByRole('menuitem', { name: 'New Folder' }).click()

  const dialog = page.getByRole('dialog', { name: 'New folder' })
  const create = dialog.getByRole('button', { name: 'Create folder' })
  await expect(create).toBeDisabled()
  const title = `Folder ${randomUUID().slice(0, 8)}`
  await dialog.getByLabel('Name').fill(title)
  await create.click()
  await expect(dialog).toBeHidden()
  await expect(tree.getByText(title, { exact: true })).toBeVisible()
})

test('resolves a comment, downloads an attachment, and trashes a document', async ({ page }) => {
  await openDocs(page)
  const { writeHeaders, collection } = await docsApi(page)
  const title = `Docs Review ${randomUUID().slice(0, 8)}`
  const created = await page.request.post(collection, {
    headers: { ...writeHeaders, 'Idempotency-Key': randomUUID() },
    data: { title, content: '<p><a href="https://example.test/">Review link</a></p>', content_format: 'html' },
  })
  expect(created.status()).toBe(201)
  const { id } = await created.json()
  await openDocumentAfterReload(page, title)
  const viewer = page.locator(`[data-document-id="${id}"]`)
  await expect(viewer.getByRole('heading', { name: title, exact: true })).toBeVisible()

  // Retheming the shared tokens must also retheme this copied surface and
  // editor-rendered links. CI runs the same check in both color modes.
  await viewer.evaluate(element => {
    element.style.setProperty('--color-olympus-surface', 'rgb(12, 34, 56)')
    element.style.setProperty('--color-olympus-primary', 'rgb(78, 90, 123)')
  })
  await expect(viewer).toHaveCSS('background-color', 'rgb(12, 34, 56)')
  await expect(viewer.getByRole('link', { name: 'Review link' })).toHaveCSS('color', 'rgb(78, 90, 123)')
  await viewer.evaluate(element => {
    element.style.removeProperty('--color-olympus-surface')
    element.style.removeProperty('--color-olympus-primary')
  })

  const toggle = viewer.getByRole('button', { name: 'Toggle comments' })
  const sidebar = page.getByRole('complementary', { name: 'Document comments' })
  await toggle.click()
  await expect(toggle).toHaveAttribute('aria-expanded', 'true')
  await expect(sidebar).toBeVisible()
  await page.getByPlaceholder('Add a comment...').fill('Review this draft')
  await page.getByRole('button', { name: 'Add Comment', exact: true }).click()
  await expect(page.getByText('Review this draft', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Resolve', exact: true }).click()
  await expect(page.getByText('Resolved by Test Owner')).toBeVisible()
  await sidebar.getByRole('button', { name: 'Close comments' }).click()
  await expect(sidebar).toHaveCount(0)

  // The viewer's comment count opens the same editable panel.
  await viewer.getByRole('button', { name: '1 comment', exact: true }).click()
  await expect(sidebar.getByPlaceholder('Add a comment...')).toBeVisible()
  await expect(page.getByText('Review this draft', { exact: true })).toHaveCount(1)
  await expect(toggle).toHaveAttribute('aria-expanded', 'true')
  await toggle.click()
  await expect(sidebar).toHaveCount(0)

  await page.getByRole('button', { name: 'Attachments', exact: true }).click()
  const uploaded = page.waitForResponse(response => new URL(response.url()).pathname.endsWith(`/documents/${id}/attachments`)
    && response.request().method() === 'POST')
  await page.locator('input[type="file"]').setInputFiles({
    name: 'fixture.txt', mimeType: 'text/plain', buffer: Buffer.from('Docs attachment fixture'),
  })
  expect((await uploaded).status()).toBe(201)
  const link = page.getByRole('link', { name: 'fixture.txt' })
  await expect(link).toBeVisible()
  const download = page.waitForEvent('download')
  await page.getByRole('link', { name: 'Download' }).click()
  expect((await download).suggestedFilename()).toBe('fixture.txt')
  await page.getByRole('button', { name: 'Close attachments' }).click()

  await page.getByRole('button', { name: 'Document options' }).click()
  const deleted = page.waitForResponse(response => new URL(response.url()).pathname.endsWith(`/documents/${id}`)
    && response.request().method() === 'DELETE')
  page.once('dialog', dialog => dialog.accept())
  await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
  expect((await deleted).status()).toBe(204)
  await expect(page.getByRole('heading', { name: title })).toHaveCount(0)
})

test('keeps the local draft and stops autosave when the server version changes', async ({ page }) => {
  await openDocs(page)
  const { headers, writeHeaders, collection } = await docsApi(page)
  const title = `Conflict ${randomUUID().slice(0, 8)}`
  const created = await page.request.post(collection, { headers: { ...writeHeaders, 'Idempotency-Key': randomUUID() }, data: { title, content: 'Starting draft' } })
  expect(created.status()).toBe(201)
  const document = await created.json()
  const url = `${collection}/${document.id}`

  await openDocumentAfterReload(page, title)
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
  await expect(page.getByRole('dialog').getByText('The original lighthouse draft.')).toBeVisible()
})
