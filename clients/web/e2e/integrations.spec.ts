import { randomUUID } from 'node:crypto'
import { expect, test } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')

test('edits an MCP server and issues and revokes an AI Gateway key', async ({ page }, testInfo) => {
  await page.goto(base.replace(/\/$/, '') + '/w/test-workspace/integrations')
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Integrations', exact: true })).toBeVisible()
  if (testInfo.project.name === 'dark') await expect(page.locator('html')).toHaveClass('dark')
  else await expect(page.locator('html')).not.toHaveClass(/dark/)

  // A seeded server definition exercises both the card and the edit modal without egress.
  await page.getByRole('button', { name: /^MCP Servers/ }).click()
  const serverName = /^Reference MCP/
  await page.getByText(serverName).first().click()
  const server = page.getByRole('dialog', { name: 'Configure MCP Server' })
  const newName = `Reference MCP ${randomUUID().slice(0, 8)}`
  await server.getByPlaceholder('e.g., Brave Search').fill(newName)
  await server.getByRole('button', { name: 'Save Changes' }).click()
  await expect(server).toBeHidden()
  await expect(page.getByText(newName, { exact: true })).toBeVisible()

  await page.getByRole('button', { name: /^Installed/ }).click()
  await page.getByRole('button', { name: 'Generate key' }).click()
  const gateway = page.getByRole('dialog', { name: 'AI Gateway' })
  await gateway.getByRole('button', { name: 'New Key' }).click()
  const keyName = `Integration browser ${randomUUID().slice(0, 8)}`
  await gateway.getByPlaceholder('Key name (e.g., Production)').fill(keyName)
  await gateway.getByRole('button', { name: 'Generate', exact: true }).click()
  await expect(gateway.getByText('Copy your API key now')).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(gateway).toBeHidden()
  await page.reload()
  await expect(page.getByText(keyName, { exact: true })).toBeVisible()
  await page.getByRole('button', { name: `Revoke ${keyName}` }).click()
  await expect(page.getByText(keyName, { exact: true })).toBeHidden()
})
