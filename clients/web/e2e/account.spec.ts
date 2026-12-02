import { createHmac } from 'node:crypto'
import { expect, test } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const spa = (path: string) => base.replace(/\/$/, '') + '/' + path

test('edits a profile, finds a channel, changes password and deletes the account', async ({ page }, testInfo) => {
  const mode = testInfo.project.name
  const email = `account-${mode}@example.test`
  const oldPassword = 'Fixture-password-2026'
  const newPassword = 'Fixture-password-2027'

  await page.goto(spa('w/test-workspace/profile'))
  await page.getByLabel('Email', { exact: true }).fill(email)
  await page.getByLabel('Password', { exact: true }).fill(oldPassword)
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page).toHaveURL(url => url.pathname === spa('w/test-workspace/profile'))
  await page.goto('/w/test-workspace/profile?from=bookmark')
  await expect(page).toHaveURL(url => url.pathname === spa('w/test-workspace/profile') && url.searchParams.get('from') === 'bookmark')
  await expect(page.getByRole('heading', { name: 'Profile Information' })).toBeVisible()
  if (mode === 'dark') await expect(page.locator('html')).toHaveClass(/\bdark\b/)
  else await expect(page.locator('html')).not.toHaveClass(/\bdark\b/)

  await page.getByLabel('Name', { exact: true }).fill('Updated Account Fixture')
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Saved', exact: true })).toBeVisible()
  await page.reload()
  await expect(page.getByLabel('Name', { exact: true })).toHaveValue('Updated Account Fixture')

  await page.keyboard.press('Control+k')
  const palette = page.getByRole('dialog')
  await palette.getByPlaceholder('Search commands and agents…').fill('Account Fixtures')
  await expect(palette.getByText('Account Fixtures', { exact: true })).toBeVisible()
  await page.keyboard.press('Escape')

  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: 'Password', exact: true }).click()
  await page.getByLabel('Current Password', { exact: true }).fill(oldPassword)
  await page.getByLabel('New Password', { exact: true }).fill(newPassword)
  await page.getByLabel('Confirm Password', { exact: true }).fill(newPassword)
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Saved', exact: true })).toBeVisible()

  await page.getByRole('button', { name: 'Danger Zone', exact: true }).click()
  await page.getByRole('button', { name: 'Delete Account', exact: true }).click()
  const confirmation = page.getByRole('dialog')
  await confirmation.getByLabel('Password', { exact: true }).fill(newPassword)
  await confirmation.getByRole('button', { name: 'Delete Account', exact: true }).click()
  await expect(page).toHaveURL(url => url.pathname === spa('login'))
})

test('loads the standalone Telegram entry with signed launch data and approves a request', async ({ page }, testInfo) => {
  const mode = testInfo.project.name === 'dark' ? 'dark' : 'light'
  const title = `Telegram rollout approval ${mode}`
  const authDate = Math.floor(Date.now() / 1000).toString()
  const user = JSON.stringify({ id: 7742, username: 'fixture' })
  const key = createHmac('sha256', 'WebAppData').update('e2e-telegram-fixture').digest()
  const hash = createHmac('sha256', key).update(`auth_date=${authDate}\nuser=${user}`).digest('hex')
  const initData = new URLSearchParams({ auth_date: authDate, user, hash }).toString()

  // Simulate only the Telegram bridge. The entry and all signed requests go
  // through the configured backend, with no browser session or external calls.
  await page.route('https://telegram.org/js/telegram-web-app.js', route => route.fulfill({
    contentType: 'application/javascript',
    body: `window.Telegram = { WebApp: { initData: ${JSON.stringify(initData)}, colorScheme: ${JSON.stringify(mode)} } };`,
  }))
  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto('/telegram/mini-app?panel=approvals')
  await expect(page).toHaveURL(url => url.pathname === spa('telegram/mini-app') && url.searchParams.get('panel') === 'approvals')
  await expect(page.getByText('Linked', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Open workspace navigation' })).toHaveCount(0)
  await page.getByRole('button', { name: new RegExp(title) }).click()
  await page.getByRole('button', { name: 'Approve', exact: true }).click()
  await expect(page.getByText(/approved by Test Owner/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'Approve', exact: true })).toHaveCount(0)
})
