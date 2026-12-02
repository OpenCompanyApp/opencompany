import { randomUUID } from 'node:crypto'
import { expect, test, type Page } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const spa = (path: string) => base.replace(/\/$/, '') + '/w/test-workspace/' + path

async function signIn(page: Page, destination: string) {
    await page.goto(spa(destination), { waitUntil: 'domcontentloaded' })
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()
}

/** Monaco uses a textarea input. Paste-style insertion goes through its model. */
async function writeCode(page: Page, source: string) {
    const editor = page.getByRole('textbox', { name: /^Code editor/ })
    await editor.focus()
    await editor.press('ControlOrMeta+A')
    await page.keyboard.insertText(source)
}

test('opens archived source, then creates, runs, edits, pauses and deletes a script routine', async ({ page }, testInfo) => {
    await signIn(page, 'routines')
    await expect(page.getByRole('heading', { name: 'Routines' })).toBeVisible()
    if (testInfo.project.name === 'dark') await expect(page.locator('html')).toHaveClass('dark')
    else await expect(page.locator('html')).not.toHaveClass(/dark/)

    await page.getByRole('button', { name: 'Actions for Archived script fixture' }).click()
    await page.getByRole('button', { name: 'Edit', exact: true }).click()
    await page.getByRole('button', { name: /legacy · unadmitted/ }).click()
    const history = page.getByRole('dialog', { name: 'Preserved script source' })
    await expect(history.getByText('legacy_fixture = true')).toBeVisible()
    await history.getByRole('button', { name: 'Replace editor text with this source' }).click()
    await page.getByRole('button', { name: 'Back to routines' }).click()

    await page.getByRole('button', { name: 'New', exact: true }).click()
    const name = `Browser routine ${randomUUID().slice(0, 8)}`
    await page.getByRole('textbox', { name: 'Routine name' }).fill(name)
    await page.getByLabel('Agent', { exact: true }).selectOption({ label: 'Test Agent' })
    await page.getByRole('button', { name: 'Script', exact: true }).click()
    await writeCode(page, 'puts "routine smoke output"')
    await expect(page.getByText('Next runs', { exact: true })).toBeVisible()
    await page.getByRole('button', { name: 'Create', exact: true }).click()
    await expect(page.getByText(name, { exact: true })).toBeVisible()
    await page.getByRole('button', { name: `Actions for ${name}` }).click()
    await page.getByRole('button', { name: 'Edit', exact: true }).click()

    await page.getByRole('button', { name: 'Run', exact: true }).click()
    await page.getByRole('button', { name: /^completed/ }).click()
    const run = page.getByRole('dialog', { name: 'Run Details' })
    await expect(run.getByText('routine smoke output', { exact: true })).toBeVisible()
    await page.keyboard.press('Escape')

    const edited = `${name} edited`
    await page.getByRole('textbox', { name: 'Routine name' }).fill(edited)
    await page.getByRole('button', { name: 'Save', exact: true }).click()
    await page.getByRole('button', { name: `Pause ${edited}` }).click()
    await expect(page.getByRole('button', { name: `Enable ${edited}` })).toBeVisible()

    await page.getByRole('button', { name: `Actions for ${edited}` }).click()
    page.once('dialog', dialog => dialog.accept())
    await page.getByRole('button', { name: 'Delete', exact: true }).click()
    await expect(page.getByText(edited, { exact: true })).toHaveCount(0)
})

/** Wait for the backend response before asserting asynchronous output. */
async function consoleCommand(page: Page, action: () => Promise<void>) {
    const [response] = await Promise.all([
        page.waitForResponse(response => response.url().endsWith('/developer/code-executions')
            && response.request().method() === 'POST'),
        action(),
    ])
    expect(response.ok()).toBe(true)
}

test('loads tool documentation and validates and runs Ruby from Monaco', async ({ page }) => {
    await signIn(page, 'developer/tools')
    await expect(page.getByRole('heading', { name: 'Tool Catalog' })).toBeVisible()
    await expect(page.getByText('Loading tool catalog...')).toHaveCount(0)
    await expect(page.getByText('Guides', { exact: true })).toBeVisible()
    await page.goto(spa('developer/code-console'), { waitUntil: 'domcontentloaded' })
    await expect(page.getByRole('heading', { name: 'Code Console' })).toBeVisible()

    await writeCode(page, 'puts "hello from the console"; 6 * 7')
    await consoleCommand(page, () => page.getByRole('button', { name: 'Validate' }).click())
    await expect(page.getByText('Validation passed. Nothing was executed.')).toBeVisible()
    await expect(page.getByText('Return: 42', { exact: true })).toHaveCount(0)
    await expect(page.getByText('hello from the console', { exact: true })).toHaveCount(0)
    await consoleCommand(page, () => page.getByRole('textbox', { name: /^Code editor/ }).press('ControlOrMeta+Enter'))
    await expect(page.getByText('hello from the console', { exact: true })).toBeVisible()
    await expect(page.getByText('Return: 42', { exact: true })).toBeVisible()

    await writeCode(page, 'puts "before error"\n[1, ,2]\n')
    await consoleCommand(page, () => page.getByRole('button', { name: 'Validate' }).click())
    await expect(page.getByText(/^\[syntax_error\] at 2/)).toBeVisible()
    await expect(page.getByText(/^Repair:/)).toBeVisible()
    const marker = page.locator('.monaco-editor .squiggly-error').first()
    await expect(marker).toBeVisible()
    await writeCode(page, '42 # repaired')
    await expect(marker).toHaveCount(0)

    await page.getByRole('link', { name: 'API Reference' }).click()
    await expect(page.getByRole('heading', { name: 'Tool Catalog' })).toBeVisible()
})
