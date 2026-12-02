import { createHmac, randomUUID } from 'node:crypto'
import { expect, test } from './fixtures'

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
  await page.getByRole('button', { name: 'Appearance', exact: true }).click()
  const otherMode = mode === 'dark' ? 'Light' : 'Dark'
  await page.getByRole('button', { name: otherMode, exact: true }).click()
  await expect(page.locator('html')).toHaveClass(new RegExp(`\\b${otherMode.toLowerCase()}\\b`))
  await page.getByRole('button', { name: 'System', exact: true }).click()

  await page.getByRole('button', { name: 'Password', exact: true }).click()
  await page.getByLabel('Current Password', { exact: true }).fill(oldPassword)
  await page.getByLabel('New Password', { exact: true }).fill(newPassword)
  await page.getByLabel('Confirm Password', { exact: true }).fill(newPassword)
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Saved', exact: true })).toBeVisible()

  await page.getByRole('button', { name: 'Profile', exact: true }).click()
  await page.getByLabel('Email', { exact: true }).fill(`updated-${email}`)
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByText('Your email address is unverified.')).toBeVisible()
  await page.getByRole('button', { name: 'Click here to re-send the verification email.' }).click()
  await expect(page.getByText('A new verification link has been sent to your email address.')).toBeVisible()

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

  // Telegram launches with a fragment, so the raw credential never reaches
  // the server through the redirect URL or a browser Referer header.
  const hashParams = new URLSearchParams({
    tgWebAppData: initData,
    tgWebAppThemeParams: JSON.stringify({ bg_color: mode === 'dark' ? '#171717' : '#f7f7f7' }),
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto(`/telegram/mini-app?panel=approvals#${hashParams}`)
  await expect(page).toHaveURL(url => url.pathname === spa('telegram/mini-app') && url.searchParams.get('panel') === 'approvals')
  await expect(page.getByText('Linked', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Open workspace navigation' })).toHaveCount(0)
  await page.getByRole('button', { name: new RegExp(title) }).click()
  await page.getByRole('button', { name: 'Approve', exact: true }).click()
  await expect(page.getByText(/approved by Test Owner/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'Approve', exact: true })).toHaveCount(0)
})

test('opens a Mini App document link and retains the panel target across reloads', async ({ page }) => {
  const authDate = Math.floor(Date.now() / 1000).toString()
  const user = JSON.stringify({ id: 7742, username: 'fixture' })
  const key = createHmac('sha256', 'WebAppData').update('e2e-telegram-fixture').digest()
  const hash = createHmac('sha256', key).update(`auth_date=${authDate}\nuser=${user}`).digest('hex')
  const initData = new URLSearchParams({ auth_date: authDate, user, hash }).toString()
  const fragment = '#' + new URLSearchParams({ tgWebAppData: initData })

  await page.goto(spa('w/test-workspace/profile'))
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Profile Information' })).toBeVisible()

  // The compact Telegram list shows the latest documents. Create a fresh
  // target through the API so other tests cannot push it out of that window.
  const headers = { Origin: new URL(page.url()).origin, Accept: 'application/json' }
  const me = await (await page.request.get('/api/v1/me', { headers })).json()
  const workspace = me.memberships.find((item: { workspace: { slug: string } }) => item.workspace.slug === 'test-workspace').workspace.id
  const xsrf = (await page.context().cookies()).find(cookie => cookie.name === 'XSRF-TOKEN')
  expect(xsrf).toBeDefined()
  const name = `Mini App link ${randomUUID()}`
  const created = await page.request.post(`/api/v1/workspaces/${workspace}/documents`, {
    headers: { ...headers, 'X-XSRF-TOKEN': decodeURIComponent(xsrf!.value), 'Idempotency-Key': randomUUID() },
    data: { title: name },
  })
  expect(created.status()).toBe(201)
  const { id } = await created.json()

  await page.goto(spa('telegram/mini-app') + '?panel=docs' + fragment)
  const item = page.getByRole('button', { name, exact: false })
  await expect(item).toBeVisible()
  await item.click()
  const title = page.getByRole('heading', { name, exact: true })
  await expect(title).toBeVisible()
  const miniAppUrl = new URL(page.url())
  expect(miniAppUrl.searchParams.get('target_id')).toBe(id)
  expect(miniAppUrl.hash).toBe(fragment)
  await page.reload()
  await expect(title).toBeVisible()

  await page.getByRole('button', { name: 'Open in web', exact: true }).click()
  await expect(page).toHaveURL(url => url.pathname === spa('w/test-workspace/docs') && url.searchParams.get('document') === id)
  await expect(title).toBeVisible()
  await page.reload()
  await expect(title).toBeVisible()

  miniAppUrl.searchParams.set('target_id', '93e8d303-a1e8-415b-89b8-3d66fbbd73b6')
  await page.goto(miniAppUrl.href)
  await expect(page.getByRole('alert')).toHaveText('Item not found.')
})
