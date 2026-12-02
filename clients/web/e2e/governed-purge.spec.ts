import { expect, test, type Page } from './fixtures'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const workspaceUrl = base.replace(/\/$/, '') + '/w/purge-team'

async function login(page: Page, email: string) {
  await expect(page.getByRole('heading', { name: 'Welcome back' })).toBeVisible()
  await page.getByLabel('Email', { exact: true }).fill(email)
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
}

test('requests and completes a Team purge through the approval detail', async ({ page, context }, testInfo) => {
  const name = `Retired inventory (${testInfo.project.name})`
  await page.goto(`${workspaceUrl}/tables`)
  await login(page, 'purge-requester@example.test')
  await page.getByRole('button', { name: 'Trash', exact: true }).click()

  const trash = page.getByRole('dialog', { name: 'Tables trash' })
  const item = trash.getByRole('listitem').filter({ hasText: name })
  await expect(item.getByText('Expired, awaiting purge approval')).toBeVisible()
  await item.getByRole('button', { name: 'Purge', exact: true }).click()
  const accepted = page.waitForResponse(response => response.request().method() === 'DELETE' && response.url().endsWith('/purge'))
  await trash.getByRole('button', { name: 'Confirm purge' }).click()
  const acceptance = await accepted
  expect(acceptance.status()).toBe(202)
  const { decision_url: decisionUrl } = await acceptance.json()
  await expect(item.getByText('Purge approval pending')).toBeVisible()
  const link = item.getByRole('link', { name: 'View approval' })
  await link.click()
  await expect(page.getByRole('heading', { name: `Permanently remove ${name}` })).toBeVisible()
  await expect(page.getByRole('region', { name: 'Purge scope' })).toContainText('Tables trash · 1 item')
  await expect(page.getByRole('button', { name: 'Approve', exact: true })).toHaveCount(0)

  // Sign in as the distinct eligible responder and follow the same SPA link.
  const url = page.url()
  await context.clearCookies()
  await page.goto(url)
  await login(page, 'purge-approver@example.test')
  const approve = page.getByRole('button', { name: 'Approve', exact: true })
  await expect(approve).toBeVisible()
  const csrf = (await context.cookies()).find(cookie => cookie.name === 'XSRF-TOKEN')
  expect(csrf).toBeDefined()
  const submitted = page.waitForRequest(request => request.method() === 'POST' && new URL(request.url()).pathname === decisionUrl)
  const decided = page.waitForResponse(response => response.request().method() === 'POST' && new URL(response.url()).pathname === decisionUrl)
  // Simulate a second decision arriving after the SPA submitted the first one.
  const [duplicate] = await Promise.all([
    submitted.then(request => context.request.post(request.url(), {
      headers: { 'X-XSRF-TOKEN': decodeURIComponent(csrf!.value), Origin: new URL(request.url()).origin },
      data: { decision: 'approved' },
    })),
    approve.click(),
  ])
  expect([duplicate.status(), (await decided).status()].sort()).toEqual([200, 409])
  await expect(page.getByRole('status').filter({ hasText: 'Purge complete' })).toBeVisible()

  await page.goto(`${workspaceUrl}/tables`)
  await page.getByRole('button', { name: 'Trash', exact: true }).click()
  await expect(trash.getByText('Loading trash…')).toHaveCount(0)
  await expect(trash.getByRole('listitem').filter({ hasText: name })).toHaveCount(0)
})
