import { expect, test } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const settingsPath = base.replace(/\/$/, '') + '/w/test-workspace/settings'

test('saves workspace settings and manages a local storage disk', async ({ page }, testInfo) => {
  const name = `Test Organization (${testInfo.project.name})`
  const diskName = `Extra local disk (${testInfo.project.name})`

  await page.goto(settingsPath)
  await expect(page.getByRole('heading', { name: 'Welcome back' })).toBeVisible()
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Settings', exact: true })).toBeVisible()
  if (testInfo.project.name === 'dark') await expect(page.locator('html')).toHaveClass('dark')
  else await expect(page.locator('html')).not.toHaveClass(/dark/)

  const organization = page.getByPlaceholder('Enter organization name')
  const originalName = await organization.inputValue()
  await organization.fill(name)
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Saved', exact: true })).toBeVisible()
  await page.reload()
  await expect(organization).toHaveValue(name)
  await organization.fill(originalName)
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Saved', exact: true })).toBeVisible()

  await page.getByRole('button', { name: 'Storage', exact: true }).click()
  await expect(page.getByText('Fixture local disk', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Add Disk' }).click()
  await page.getByPlaceholder('e.g. S3 Production').fill(diskName)
  await page.getByRole('button', { name: 'Create', exact: true }).click()
  await page.getByRole('button', { name: `Edit ${diskName}` }).click()
  await page.getByRole('button', { name: 'Test Connection' }).click()
  await expect(page.getByRole('button', { name: 'Connected!' })).toBeVisible()
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page.getByRole('button', { name: `Delete ${diskName}` }).click()
  await page.getByRole('alertdialog').or(page.getByRole('dialog')).getByRole('button', { name: 'Delete', exact: true }).click()
  await expect(page.getByText(diskName, { exact: true })).toHaveCount(0)

  await page.setViewportSize({ width: 390, height: 844 })
  await expect(page.getByRole('button', { name: 'Open workspace navigation' })).toBeVisible()
  await page.getByRole('button', { name: 'Debug', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'System Health' })).toBeInViewport()
  await expect(page.getByText('No summaries', { exact: true })).toBeVisible()
})

test('loads a retryable settings error and confirms a scoped operator command', async ({ page }) => {
  await page.goto(settingsPath)
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Organization', exact: true })).toBeVisible()

  const settings = '**/api/v1/workspaces/*/settings'
  await page.route(settings, route => route.fulfill({
    status: 403,
    json: { code: 'forbidden', message: 'Fixture settings error' },
  }))
  await page.reload()
  await expect(page.getByRole('alert')).toHaveText('Fixture settings error')
  await page.unroute(settings)
  await page.getByRole('button', { name: 'Try again' }).click()
  await expect(page.getByRole('heading', { name: 'Organization', exact: true })).toBeVisible()

  await page.getByRole('button', { name: 'Danger Zone', exact: true }).click()
  await page.getByRole('button', { name: 'Pause All', exact: true }).click()
  await expect(page.getByRole('dialog', { name: 'Pause All Agents' })).toBeVisible()
  await page.getByRole('button', { name: 'Confirm', exact: true }).click()
  await expect(page.getByRole('status')).toContainText('paused')
  await page.getByRole('button', { name: 'Debug', exact: true }).click()
  await page.getByRole('button', { name: 'Resume All', exact: true }).click()
  await expect(page.getByText(/agent\(s\).*resumed/)).toBeVisible()
})
