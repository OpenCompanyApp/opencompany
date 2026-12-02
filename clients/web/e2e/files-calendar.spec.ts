import { expect, test } from './fixtures'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const workspaceUrl = base.replace(/\/$/, '') + '/w/test-workspace'

test('opens a folder, uploads and previews a file, and edits and exports the calendar', async ({ page }, testInfo) => {
  const dark = testInfo.project.name === 'dark'
  const mode = dark ? 'Dark' : 'Light'
  const folder = `Project files (${mode})`
  const original = `Planning session (${mode})`
  const updated = `Updated planning session (${mode})`

  await page.goto(`${workspaceUrl}/files`)
  await expect(page.getByRole('heading', { name: 'Welcome back' })).toBeVisible()
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  if (dark) await expect(page.locator('html')).toHaveClass('dark')
  else await expect(page.locator('html')).not.toHaveClass(/dark/)

  const main = page.getByRole('main')
  await main.locator('aside').getByRole('button', { name: folder, exact: true }).click()
  await expect(main.getByText('This folder is empty', { exact: true })).toBeVisible()
  await main.locator('input[type=file]').setInputFiles({
    name: 'meeting-notes.txt', mimeType: 'text/plain', buffer: Buffer.from('Agenda for planning'),
  })
  const file = main.getByRole('button', { name: /meeting-notes\.txt/ })
  await expect(file).toBeVisible()
  await file.dblclick()
  const preview = page.getByRole('dialog')
  await expect(preview.getByText('Agenda for planning')).toBeVisible()
  const fileDownload = page.waitForEvent('download')
  await preview.getByRole('link', { name: 'Download' }).click()
  expect((await fileDownload).suggestedFilename()).toBe('meeting-notes.txt')
  await page.keyboard.press('Escape')

  await file.click()
  await page.keyboard.press('Enter')
  const renameInput = main.locator('input:focus')
  await expect(renameInput).toBeFocused()
  await renameInput.fill('updated-notes.txt')
  await renameInput.press('Enter')
  const renamed = main.getByRole('button', { name: /updated-notes\.txt/ })
  await expect(renamed).toBeVisible()
  await renamed.click()
  await page.keyboard.press('Delete')
  await page.getByRole('dialog').getByRole('button', { name: 'Move to trash', exact: true }).click()
  await expect(main.getByText('This folder is empty', { exact: true })).toBeVisible()

  await page.getByRole('link', { name: 'Calendar', exact: true }).click()
  await main.getByRole('button', { name: /^schedule$/i }).click()
  await main.getByText(original, { exact: true }).click()
  const editor = page.getByRole('dialog')
  await editor.getByPlaceholder('Event title').fill(updated)
  const saved = page.waitForResponse(response =>
    response.request().method() === 'PATCH' && new URL(response.url()).pathname.includes('/calendar/events/'),
  )
  await editor.getByRole('button', { name: 'Save', exact: true }).click()
  expect((await saved).ok()).toBe(true)
  await expect(main.getByText(updated, { exact: true })).toBeVisible()

  const calendarDownload = page.waitForEvent('download')
  await main.getByTitle('Export .ics').click()
  expect((await calendarDownload).suggestedFilename()).toBe('calendar.ics')

  await page.setViewportSize({ width: 390, height: 844 })
  await expect(main.getByRole('button', { name: /^schedule$/i })).toBeInViewport()
  await main.getByRole('button', { name: 'Calendar filters' }).click()
  await expect(page.getByRole('dialog').getByText('Filters', { exact: true })).toBeVisible()
})
