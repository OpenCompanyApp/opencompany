import { randomUUID } from 'node:crypto'
import { expect, test, type Page } from './fixtures'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? '/').split('/').filter(Boolean).join('/')
const spa = base.replace(/\/$/, '')
const workspace = '/w/test-workspace'
const missingId = '93e8d303-a1e8-415b-89b8-3d66fbbd73b6'

async function signIn(page: Page, destination = spa + workspace + '/profile') {
  await page.goto(destination)
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page).toHaveURL(url => !url.pathname.endsWith('/login'))
}

async function search(page: Page, query: string, result: RegExp) {
  await page.keyboard.press('Control+k')
  const palette = page.getByRole('dialog')
  await palette.getByPlaceholder('Search commands and agents…').fill(query)
  await palette.getByRole('button', { name: result }).click()
}

test('document search, tree selection and a legacy Docs bookmark preserve the selected document', async ({ page }) => {
  await signIn(page)
  await search(page, 'Nested Fixture', /Nested Fixture/i)
  const nested = page.getByRole('heading', { name: 'Nested Fixture', exact: true })
  await expect(nested).toBeVisible()
  const linked = new URL(page.url())
  expect(linked.searchParams.get('document')).toBeTruthy()
  await page.reload()
  await expect(nested).toBeVisible()

  const tree = page.getByRole('complementary', { name: 'Document list' })
  await tree.getByText('Docs Fixture', { exact: true }).click()
  await expect(page).toHaveURL(url => !!url.searchParams.get('document')
    && url.searchParams.get('document') !== linked.searchParams.get('document'))
  await expect(page.getByRole('heading', { name: 'Docs Fixture', exact: true })).toBeVisible()
  await page.goBack()
  await expect(nested).toBeVisible()
  await page.goto(workspace + '/docs' + linked.search)
  await expect(nested).toBeVisible()
  await page.goto(spa + workspace + '/docs?document=' + missingId)
  await expect(page.getByRole('alert')).toHaveText('Document not found.')
  await expect(nested).toHaveCount(0)

  // A denied detail must also suppress the viewer even if the tree is readable.
  await page.route('**/api/v1/workspaces/*/documents/' + linked.searchParams.get('document'), route => route.fulfill({
    status: 403, json: { code: 'forbidden', message: 'Forbidden' },
  }))
  await page.goto(linked.href)
  await expect(page.getByRole('alert')).toHaveText('Document not found.')
})

test('channel search and rail selection keep the exact conversation in the URL', async ({ page }) => {
  await signIn(page)
  await search(page, 'chat-lobby', /chat-lobby/i)
  const lobby = page.getByRole('heading', { name: 'chat-lobby', exact: true })
  await expect(lobby).toBeVisible()
  await page.reload()
  await expect(lobby).toBeVisible()
  await page.goto(spa + workspace + '/chat?channel=' + missingId)
  await expect(page.getByText('Conversation not found.', { exact: true })).toBeVisible()
  await expect(lobby).toHaveCount(0)
  await page.getByRole('button', { name: /chat-lobby/ }).click()
  await expect(page).toHaveURL(url => url.searchParams.get('channel') === 'chat-e2e-lobby')
  await expect(lobby).toBeVisible()
})

test('message search opens and scrolls to the matching message', async ({ page }) => {
  await signIn(page)
  await search(page, 'Original archive kickoff', /Original archive kickoff/i)
  const message = page.locator('[data-message-id="chat-e2e-archive-0"]')
  await expect(page).toHaveURL(url => url.searchParams.get('message') === 'chat-e2e-archive-0')
  await expect(message).toBeInViewport()
  await page.reload()
  await expect(message).toBeInViewport()
  await page.goto(spa + workspace + '/chat?channel=chat-e2e-lobby&message=' + missingId)
  await expect(page.getByRole('alert')).toHaveText('Message not found.')
})

for (const item of [
  { title: 'Review onboarding checklist (Light)', query: 'Review onboarding checklist (Light)', result: /Review onboarding checklist \(Light\)/i, path: 'tasks', missing: 'Task not found' },
  { title: 'Test Teammate', query: 'Test Teammate', result: /Test Teammate/i, path: 'profile', missing: 'Profile not found' },
  { title: 'Test Agent', query: 'Test Agent', result: /Test Agent/i, path: 'agent', missing: 'Agent not found' },
]) {
  test(`palette search opens the ${item.path} detail route`, async ({ page }) => {
    await signIn(page)
    await search(page, item.query, item.result)
    const heading = page.getByRole('heading', { name: item.title, exact: true, level: 1 })
    await expect(heading).toBeVisible()
    await expect(page).toHaveURL(url => url.pathname.startsWith(`${spa}${workspace}/${item.path}/`))
    await page.reload()
    await expect(heading).toBeVisible()
    await page.goto(`${spa}${workspace}/${item.path}/${missingId}`)
    await expect(page.getByRole('heading', { name: item.missing, exact: true })).toBeVisible()
  })
}

test('person-to-chat links and legacy Messages bookmarks open the same direct conversation', async ({ page }) => {
  await signIn(page)
  await search(page, 'Test Teammate', /Test Teammate/i)
  await expect(page.getByRole('heading', { name: 'Test Teammate', exact: true })).toBeVisible()
  const person = new URL(page.url()).pathname.split('/').at(-1)!
  await page.getByRole('link', { name: 'Send Message', exact: true }).click()
  const title = page.getByRole('heading', { name: 'Test Teammate', exact: true })
  await expect(title).toBeVisible()
  const channel = new URL(page.url()).searchParams.get('channel')
  expect(channel).toBeTruthy()
  await page.reload()
  await expect(title).toBeVisible()
  await page.goto(`${workspace}/messages/${person}?from=bookmark`)
  await expect(page).toHaveURL(url => url.searchParams.get('channel') === channel && url.searchParams.get('from') === 'bookmark')
  await page.goto(`${workspace}/messages/${missingId}`)
  await expect(page.getByText('Conversation not found.', { exact: true })).toBeVisible()
})

test('an invitation link opens the intended workspace and survives reload', async ({ page }) => {
  await signIn(page)
  const origin = new URL(page.url()).origin
  const headers = { Origin: origin, Accept: 'application/json' }
  const me = await (await page.request.get('/api/v1/me', { headers })).json()
  const workspaceId = me.memberships.find((item: { workspace: { slug: string } }) => item.workspace.slug === 'test-workspace').workspace.id
  const xsrf = (await page.context().cookies()).find(cookie => cookie.name === 'XSRF-TOKEN')
  expect(xsrf).toBeDefined()
  const invitation = await page.request.post(`/api/v1/workspaces/${workspaceId}/invitations`, {
    headers: { ...headers, 'X-XSRF-TOKEN': decodeURIComponent(xsrf!.value), 'Idempotency-Key': randomUUID() },
    data: { email: `${randomUUID()}@example.test`, role: 'member' },
  })
  expect(invitation.status()).toBe(201)
  const url = new URL((await invitation.json()).acceptance_url)
  await page.goto(url.pathname)
  await expect(page.getByText('Test Workspace', { exact: true })).toBeVisible()
  await page.reload()
  await expect(page.getByText('Test Workspace', { exact: true })).toBeVisible()
  await page.goto(spa + '/invite/' + missingId)
  await expect(page.getByRole('heading', { name: 'Invitation unavailable' })).toBeVisible()
})

test('password reset reads the email and token from the email-link URL', async ({ page }) => {
  const path = `${spa}/reset-password/${missingId}?email=owner%40example.test`
  await page.goto(path)
  await expect(page.getByLabel('Email', { exact: true })).toHaveValue('owner@example.test')
  await page.reload()
  await expect(page.getByLabel('Email', { exact: true })).toHaveValue('owner@example.test')
  await page.getByLabel('New password', { exact: true }).fill('Fixture-password-2040')
  await page.getByLabel('Confirm password', { exact: true }).fill('Fixture-password-2040')
  await page.getByRole('button', { name: 'Reset password' }).click()
  await expect(page.getByText(/token is invalid/i)).toBeVisible()
})

test('table directory links keep the table on reload and report a missing table', async ({ page }) => {
  await signIn(page, spa + workspace + '/tables')
  await page.getByRole('link', { name: /Reference Inventory/ }).click()
  const name = page.getByRole('textbox', { name: 'Table name' })
  await expect(name).toHaveValue('Reference Inventory')
  await page.reload()
  await expect(name).toHaveValue('Reference Inventory')
  await page.goto(spa + workspace + '/tables/' + missingId)
  await expect(page.getByRole('alert')).toHaveText('Table not found.')
})

test('routine editor links keep the routine on reload and report a missing routine', async ({ page }) => {
  await signIn(page, spa + workspace + '/routines')
  await page.getByRole('button', { name: 'Actions for Archived script fixture' }).click()
  await page.getByRole('button', { name: 'Edit', exact: true }).click()
  const routine = page.getByRole('textbox', { name: 'Routine name' })
  await expect(routine).toHaveValue('Archived script fixture')
  await page.reload()
  await expect(routine).toHaveValue('Archived script fixture')
  await page.goto(spa + workspace + '/routines/' + missingId + '/edit')
  await expect(page.getByRole('alert')).toHaveText('Routine not found.')
})

test('the failed-work digest link keeps its task filter on reload', async ({ page }, testInfo) => {
  await signIn(page, spa + workspace + '/tasks?status=failed')
  const failed = page.getByRole('button', { name: 'Failed', exact: true })
  await expect(failed).toBeVisible()
  await expect(page.getByText('No tasks match the current filters')).toBeVisible()
  await page.reload()
  await expect(failed).toBeVisible()
  await failed.click()
  // Select another status and verify the link now describes the new view.
  await page.getByRole('button', { name: 'Pending', exact: true }).click()
  await page.keyboard.press('Escape')
  await expect(page).toHaveURL(url => url.searchParams.get('status') === 'pending')
  const mode = testInfo.project.name === 'dark' ? 'Dark' : 'Light'
  await expect(page.getByRole('link', { name: `Review onboarding checklist (${mode})` })).toBeVisible()
})

test('Telegram identity claim results open Integrations and are consumed once', async ({ page }) => {
  await signIn(page, spa + workspace + '/integrations?linked=1')
  const heading = page.getByRole('heading', { name: 'Integrations', exact: true })
  const linked = page.getByText('Telegram linked to your OpenCompany account.', { exact: true })
  await expect(heading).toBeVisible()
  await expect(linked).toBeVisible()
  await expect(page).toHaveURL(url => !url.searchParams.has('linked'))
  await page.reload()
  await expect(heading).toBeVisible()
  await expect(linked).toHaveCount(0)

  await page.goto(spa + workspace + '/integrations?link_error=invalid')
  await expect(page.getByText('That Telegram link is no longer valid. Send /link again in Telegram.', { exact: true })).toBeVisible()
})

test('the verified-email handoff lands in the authenticated workspace', async ({ page }) => {
  await signIn(page)
  // The backend verifies the signed URL before forwarding this status marker.
  await page.goto(spa + '/?verified=1')
  await expect(page).toHaveURL(url => url.pathname === spa + workspace + '/chat')
  await page.reload()
  await expect(page.getByRole('link', { name: 'Chat', exact: true })).toBeVisible()
  const unsigned = await page.goto('/email/verify/' + missingId + '/invalid')
  expect(unsigned?.status()).toBe(403)
})

test('the retired mount redirects to the root and preserves the raw query', async ({ request }) => {
  test.skip(base !== '/', 'The old mount redirects to the root install.')
  const response = await request.get('/next/w/test-workspace/docs?tag=a%2Bb&tag=a%20b', { maxRedirects: 0 })
  expect(response.status()).toBe(301)
  const destination = new URL(response.headers().location, response.url())
  expect(destination.pathname + destination.search).toBe('/w/test-workspace/docs?tag=a%2Bb&tag=a%20b')
})
