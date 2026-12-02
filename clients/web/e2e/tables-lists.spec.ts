import { randomUUID } from 'node:crypto'
import { expect, test, type Page } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const workspace = '/w/test-workspace'

async function openArea(page: Page, area: 'tables' | 'lists') {
    await page.goto(base.replace(/\/$/, '') + workspace + '/' + area)
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()
    await expect(page.getByRole('heading', { name: area === 'tables' ? 'Tables' : 'Lists', exact: true })).toBeVisible()
}

test('creates a table, edits cells, imports, exports and restores a row', async ({ page }, testInfo) => {
    await openArea(page, 'tables')
    if (testInfo.project.name === 'dark') await expect(page.locator('html')).toHaveClass('dark')
    else await expect(page.locator('html')).not.toHaveClass(/dark/)
    await expect(page.getByRole('link', { name: /Reference Inventory/ })).toBeVisible()

    const name = `Equipment ${randomUUID().slice(0, 8)}`
    await page.getByRole('button', { name: 'New Table', exact: true }).click()
    const create = page.getByRole('dialog', { name: 'Create New Table' })
    await create.getByRole('button', { name: /Inventory/ }).click()
    await create.getByRole('textbox', { name: /^Name/ }).fill(name)
    await create.getByRole('button', { name: 'Create Table' }).click()
    await page.getByRole('link', { name: new RegExp(name) }).click()
    await expect(page.getByRole('link', { name: 'Tables', exact: true })).toHaveClass(/bg-neutral-200/)

    await page.getByRole('button', { name: 'Add row' }).click()
    const cell = page.getByPlaceholder('Enter text...')
    await cell.fill('Monitor')
    const save = page.waitForResponse(response => response.request().method() === 'PATCH'
        && /\/api\/v1\/workspaces\/[^/]+\/tables\/[^/]+\/rows\/[^/]+$/.test(response.url()))
    await cell.press('Enter')
    expect((await save).ok()).toBe(true)
    await expect(cell).toHaveValue('Monitor')
    await page.reload()
    await expect(cell).toHaveValue('Monitor')

    await page.getByRole('button', { name: 'Import', exact: true }).click()
    const upload = page.waitForEvent('filechooser')
    await page.getByRole('menuitem', { name: 'Import CSV' }).click()
    await (await upload).setFiles({
        name: 'inventory.csv',
        mimeType: 'text/csv',
        buffer: Buffer.from('Item,Quantity\nHDMI cable,3\n'),
    })
    const cells = page.getByPlaceholder('Enter text...')
    const values = () => cells.evaluateAll(inputs => inputs.map(input => (input as HTMLInputElement).value))
    await expect.poll(values).toContain('HDMI cable')

    await page.getByRole('button', { name: 'Export', exact: true }).click()
    const download = page.waitForEvent('download')
    await page.getByRole('menuitem', { name: 'Export as CSV' }).click()
    expect((await download).suggestedFilename()).toBe(`${name}.csv`)

    const monitorRow = page.getByRole('row').nth((await values()).indexOf('Monitor') + 1)
    await monitorRow.hover()
    await monitorRow.getByRole('button', { name: 'Trash row' }).click()
    await page.getByRole('button', { name: 'Delete', exact: true }).click()
    await expect.poll(values).not.toContain('Monitor')
    await page.getByRole('button', { name: 'Trash', exact: true }).click()
    await expect(page.getByText('Monitor', { exact: true })).toBeVisible()
    await page.getByRole('button', { name: 'Restore', exact: true }).click()
    await expect(page.getByText('No trashed rows')).toBeVisible()
    await page.getByRole('button', { name: 'Back to rows' }).click()
    await expect.poll(values).toContain('Monitor')
})

test('creates a list item, adds a threaded comment and completes the item', async ({ page }) => {
    await openArea(page, 'lists')
    await page.getByText('Office Move', { exact: true }).click()
    await expect(page.getByText('Book movers', { exact: true })).toBeVisible()
    await page.getByRole('button', { name: 'New Item', exact: true }).click()
    const create = page.getByRole('dialog', { name: 'Create New Task' })
    const title = `Confirm access ${randomUUID().slice(0, 8)}`
    await create.getByPlaceholder('Enter task title...').fill(title)
    await create.getByRole('button', { name: 'Create Task', exact: true }).click()
    await page.getByText(title, { exact: true }).click()

    const detail = page.getByRole('dialog')
    await detail.getByPlaceholder(/Add a comment/).fill('Ask facilities about the loading dock.')
    await detail.getByRole('button', { name: 'Add comment' }).click()
    await expect(detail.getByText('Ask facilities about the loading dock.')).toBeVisible()
    await detail.getByRole('button', { name: 'Reply', exact: true }).click()
    await detail.getByPlaceholder(/Write a reply/).fill('Facilities confirmed access.')
    await detail.getByPlaceholder(/Write a reply/).press('Enter')
    await expect(detail.getByText('Facilities confirmed access.')).toBeVisible()

    await detail.getByRole('button', { name: 'Mark Complete' }).click()
    await expect(detail.getByRole('button', { name: 'Reopen Task' })).toBeVisible()
    await page.keyboard.press('Escape')
    await page.getByRole('button', { name: 'Board view' }).click()
    await expect(page.getByText(title, { exact: true })).toBeVisible()
})
