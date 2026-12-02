import { expect, test } from '@playwright/test'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const work = (path: string) => base.replace(/\/$/, '') + '/w/test-workspace/' + path

test('follows a task from its subtask list to completion, reviews an approval, and opens activity and analytics', async ({ page }, testInfo) => {
  const dark = testInfo.project.name === 'dark'
  const mode = dark ? 'Dark' : 'Light'
  const task = `Review onboarding checklist (${mode})`
  const approval = `Review access request (${mode})`

  await page.goto(work('tasks'))
  await expect(page.getByRole('heading', { name: 'Welcome back' })).toBeVisible()
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  if (dark) await expect(page.locator('html')).toHaveClass('dark')
  else await expect(page.locator('html')).not.toHaveClass(/dark/)

  const taskLink = page.getByRole('link', { name: task, exact: true })
  await expect(taskLink).toBeVisible()
  // The newest parent is expanded by default. Verify the chosen task's
  // children are reachable whether this project's parent is first or second.
  const row = taskLink.locator('xpath=../..')
  const expand = row.getByRole('button', { name: 'Show subtasks' })
  if (await expand.isVisible()) await expand.click()
  await expect(page.getByRole('link', { name: `Check permissions (${mode})`, exact: true })).toBeVisible()

  await taskLink.click()
  await expect(page.getByText('Read the migration notes', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Start', exact: true }).click()
  await page.getByRole('button', { name: 'Pause', exact: true }).click()
  await page.getByRole('button', { name: 'Resume', exact: true }).click()
  await page.getByRole('button', { name: 'Complete', exact: true }).click()
  await expect(page.getByText('Completed', { exact: true }).first()).toBeVisible()

  await page.getByRole('link', { name: 'Approvals', exact: true }).click()
  await page.getByRole('link', { name: approval, exact: true }).click()
  await expect(page.getByText('onboarding/notes.md', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Reject', exact: true }).click()
  await expect(page.getByText('Rejected', { exact: true })).toBeVisible()

  await page.getByRole('link', { name: 'Tasks', exact: true }).click()
  await page.getByRole('main').getByRole('link', { name: 'Activity', exact: true }).click()
  await page.getByRole('button', { name: 'Completed', exact: true }).click()
  await expect(page.getByText(`Completed task: ${task}`, { exact: true })).toBeVisible()
  await page.getByRole('link', { name: 'Analytics', exact: true }).click()
  await expect(page.getByText('Total Tokens', { exact: true })).toBeVisible()

  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('link', { name: 'Tasks', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Open workspace navigation' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'All statuses' })).toBeInViewport()
  await expect(taskLink).toBeVisible()
})
