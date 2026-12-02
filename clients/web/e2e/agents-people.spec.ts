import { randomUUID } from 'node:crypto'
import { expect, test } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const workspace = base.replace(/\/$/, '') + '/w/test-workspace'

test('opens a person from Org, edits agent identity and spawns from the command palette', async ({ page }, testInfo) => {
  await page.goto(workspace + '/org')
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()

  const main = page.getByRole('main')
  await expect(main.getByText('Organization', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Tree', exact: true }).click()
  await main.getByRole('link', { name: /Test Teammate/ }).click()
  await expect(main.getByRole('heading', { name: 'Test Teammate' })).toBeVisible()
  await expect(main.getByRole('link', { name: 'Send Message' })).toBeVisible()
  if (testInfo.project.name === 'dark') await expect(page.locator('html')).toHaveClass('dark')
  else await expect(page.locator('html')).not.toHaveClass(/dark/)

  await page.getByRole('link', { name: 'Test Agent, idle' }).click()
  await expect(main.getByRole('heading', { name: 'Test Agent', exact: true, level: 1 })).toBeVisible()
  await main.getByRole('button', { name: 'Identity', exact: true }).click()
  const editor = main.getByRole('textbox', { name: 'Prompt file content' })
  const prompt = '# Identity\n\n- **Name**: Test Agent\n\nUpdated in '+testInfo.project.name
  await editor.fill(prompt)
  await main.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(main.getByText('Unsaved changes')).toHaveCount(0)
  await page.reload()
  await main.getByRole('button', { name: 'Identity', exact: true }).click()
  await expect(editor).toHaveValue(prompt)

  await page.keyboard.press('Control+k')
  const palette = page.getByRole('dialog')
  await palette.getByText('Spawn Agent', { exact: true }).click()
  const spawn = page.getByRole('dialog', { name: 'Spawn New Agent' })
  const agentName = 'New Writer ' + randomUUID().slice(0, 8)
  await spawn.getByPlaceholder('Enter a name for this agent').fill(agentName)
  await spawn.getByRole('button', { name: 'Next', exact: true }).click()
  await expect(spawn.getByRole('button', { name: 'Next', exact: true })).toBeEnabled()
  await spawn.getByRole('button', { name: 'Next', exact: true }).click()
  await spawn.getByRole('button', { name: 'Use template', exact: true }).click()
  await spawn.getByRole('button', { name: 'Spawn Agent', exact: true }).click()
  await expect(main.getByRole('heading', { name: agentName, exact: true, level: 1 })).toBeVisible()
})
