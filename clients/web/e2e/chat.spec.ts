import { randomUUID } from 'node:crypto'
import { expect, test } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const spa = (path: string) => base.replace(/\/$/, '') + path

test('opens the chat lobby, sends an attachment and starts a direct conversation', async ({ page }, testInfo) => {
    await page.goto(spa('/w/test-workspace/chat?channel=chat-e2e-lobby'))
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()
    await expect(page.getByRole('heading', { name: 'chat-lobby' })).toBeVisible()
    await expect(page.getByText('Welcome to the chat lobby.').first()).toBeVisible()
    await expect(page.locator('html')).toHaveClass(testInfo.project.name === 'dark' ? /dark/ : /light|^$/)

    const note = `Chat note ${randomUUID()}`
    await page.locator('input[type=file]').setInputFiles({
        name: 'notes.txt',
        mimeType: 'text/plain',
        buffer: Buffer.from('Planning notes'),
    })
    await page.getByPlaceholder('Message #chat-lobby...').fill(note)
    await page.getByPlaceholder('Message #chat-lobby...').press('Enter')
    const sent = page.getByRole('article').filter({ hasText: note })
    await expect(sent).toBeVisible()
    await expect(sent.getByRole('link', { name: /notes.txt/ })).toBeVisible()
    await page.reload()
    await expect(sent.getByRole('link', { name: /notes.txt/ })).toBeVisible()

    await page.getByRole('button', { name: 'New direct message' }).click()
    await page.getByRole('button', { name: /Chat Peer/ }).click()
    await expect(page.getByRole('heading', { name: 'Chat Peer' })).toBeVisible()

    await page.setViewportSize({ width: 390, height: 844 })
    await page.getByTitle('Show conversations').click()
    await expect(page.getByRole('button', { name: 'New direct message' })).toBeVisible()
})
