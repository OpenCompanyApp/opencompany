import { randomUUID } from 'node:crypto'
import { expect, test } from './fixtures'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? '/').split('/').filter(Boolean).join('/')
const spa = (path: string) => base.replace(/\/$/, '') + path

test('loads the workspace shell, switches workspaces, changes theme and signs out', async ({ page }, testInfo) => {
    const entry = await page.goto(spa('/w/test-workspace'))
    expect(entry?.ok(), `SPA entry returned HTTP ${entry?.status()}`).toBe(true)
    await expect(page.getByRole('heading', { name: 'Welcome back' })).toBeVisible()
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()

    await expect(page.getByRole('button', { name: 'Test Workspace', exact: true })).toBeVisible()
    await expect(page.getByRole('link', { name: 'Test Agent, idle' })).toBeVisible()
    await expect(page.getByRole('link', { name: 'Chat', exact: true })).toHaveAttribute('href', spa('/w/test-workspace/chat'))

    // The base fixture includes one workspace. Create the second via the UI to
    // verify membership refresh before exercising the API-independent switcher.
    await page.getByRole('button', { name: 'Test Workspace' }).click()
    await page.getByRole('link', { name: 'New workspace' }).click()
    const name = `Second Workspace ${testInfo.project.name} ${randomUUID().slice(0, 8)}`
    await page.getByLabel('Workspace name').fill(name)
    await page.getByRole('button', { name: 'Create Workspace' }).click()
    await expect(page.getByRole('button', { name, exact: true })).toBeVisible()

    await page.getByRole('button', { name, exact: true }).click()
    await page.getByRole('link', { name: 'Test Workspace', exact: true }).click()
    await expect(page.getByRole('button', { name: 'Test Workspace', exact: true })).toBeVisible()
    await expect(page.getByRole('link', { name: 'Test Agent, idle' })).toBeVisible()

    const initialDark = testInfo.project.name === 'dark'
    if (initialDark) await expect(page.locator('html')).toHaveClass('dark')
    else await expect(page.locator('html')).not.toHaveClass(/dark/)
    await page.getByRole('button', { name: 'User menu' }).click()
    await page.getByRole('menuitem', { name: initialDark ? 'Light mode' : 'Dark mode' }).click()
    await expect(page.locator('html')).toHaveClass(initialDark ? 'light' : 'dark')
    await page.reload()
    await expect(page.locator('html')).toHaveClass(initialDark ? 'light' : 'dark')
    await expect(page.getByRole('button', { name: 'Test Workspace', exact: true })).toBeVisible()

    await page.getByRole('button', { name: 'User menu' }).click()
    await page.getByRole('menuitem', { name: 'Sign out' }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Sign out' }).click()
    await expect(page.getByRole('heading', { name: 'Welcome back' })).toBeVisible()
    await page.goto(spa('/w/test-workspace'))
    await expect(page.getByRole('heading', { name: 'Welcome back' })).toBeVisible()
})

test('renders shell and area icons while third-party requests are blocked', async ({ page }) => {
    // The automatic fixture blocks external origins before the first navigation.
    await page.goto(spa('/w/test-workspace/tables'))
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()

    await expect(page.getByRole('heading', { name: 'Tables', exact: true })).toBeVisible()
    await expect(page.getByRole('link', { name: 'Tables', exact: true }).locator('svg path')).toBeVisible()
    await expect(page.getByRole('button', { name: 'New Table', exact: true }).locator('svg path')).toBeVisible()
})

test('root and protected bookmarks use SPA auth and retain the intended page', async ({ page }) => {
    await page.goto(spa('/'))
    await expect(page.getByRole('heading', { name: 'Welcome back' })).toBeVisible()
    await expect(page).toHaveURL(url => url.pathname === spa('/login'))

    // Fixture already has a human and a workspace, so setup and public
    // registration are closed while existing members can still sign in.
    for (const path of ['/setup', '/register']) {
        await page.goto(spa(path))
        await expect(page).toHaveURL(url => url.pathname === spa('/login'))
    }

    await page.goto(spa('/w/test-workspace/docs'))
    await expect(page).toHaveURL(url => url.searchParams.get('redirect') === '/w/test-workspace/docs')
    await expect(page.getByText('Remember me', { exact: true })).toBeVisible()
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Invalid-fixture-password')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()
    await expect(page.getByText(/credentials.*match/i)).toBeVisible()

    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()
    await expect(page).toHaveURL(url => url.pathname === spa('/w/test-workspace/docs'))
    await expect(page.getByRole('complementary', { name: 'Document list' })).toBeVisible()
})
