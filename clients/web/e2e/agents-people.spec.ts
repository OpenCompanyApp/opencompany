import { randomUUID } from 'node:crypto'
import { expect, test, type Page } from '@playwright/test'
import type { components } from '../src/api/schema'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')
const workspace = base.replace(/\/$/, '') + '/w/test-workspace'

async function signIn(page: Page) {
  await page.goto(workspace + '/org')
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page.getByRole('main').getByText('Organization', { exact: true })).toBeVisible()
}

test('opens a person from Org, edits agent identity and spawns from the command palette', async ({ page }, testInfo) => {
  await signIn(page)

  const main = page.getByRole('main')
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
  const prompt = '# Identity\n\n- **Name**: Test Agent\n\nUpdated in '+testInfo.project.name+' '+randomUUID()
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
  // The backend commits the first creation. Drop its response to exercise
  // a retry from the same draft through the real v1 endpoint.
  const attempts: { key: string | undefined; status: number }[] = []
  await page.route('**/api/v1/workspaces/*/agents', async route => {
    if (route.request().method() !== 'POST') return route.continue()
    const response = await route.fetch()
    attempts.push({ key: route.request().headers()['idempotency-key'], status: response.status() })
    if (attempts.length === 1 && response.status() === 201) return route.abort()

    return route.fulfill({ response })
  })
  const submit = spawn.getByRole('button', { name: 'Spawn Agent', exact: true })
  await submit.click()
  await expect(spawn.getByRole('alert')).toHaveText('Could not reach the server.')
  await submit.click()
  expect(attempts[0]?.key).toBeTruthy()
  await expect(spawn).toBeHidden({ timeout: 25_000 })
  await expect(main.getByRole('heading', { name: agentName, exact: true, level: 1 })).toBeVisible()
  expect(attempts).toEqual([
    { key: attempts[0].key, status: 201 },
    { key: attempts[0].key, status: 201 },
  ])
})

test('refreshes an open roster after an agent changes in another client', async ({ page }) => {
  await signIn(page)
  const idle = page.getByRole('link', { name: 'Test Agent, idle' })
  await expect(idle).toBeVisible()

  const origin = new URL(page.url()).origin
  const headers = { Origin: origin, Accept: 'application/json' }
  const session = await page.request.get('/api/v1/me', { headers })
  expect(session.ok()).toBe(true)
  const { memberships }: components['schemas']['Me'] = await session.json()
  const tenant = memberships.find(({ workspace }) => workspace.slug === 'test-workspace')
  const href = await idle.getAttribute('href')
  const agentId = href?.split('/').at(-1)

  const xsrf = (await page.context().cookies()).find(cookie => cookie.name === 'XSRF-TOKEN')
  if (!tenant || !agentId || !xsrf) throw new Error('The agent and session fixtures are required.')
  const url = '/api/v1/workspaces/' + tenant.workspace.id + '/agents/' + agentId
  const update = (status: string) => page.request.patch(url, {
    headers: { ...headers, 'X-XSRF-TOKEN': decodeURIComponent(xsrf.value) },
    data: { status },
  })

  try {
    expect((await update('working')).ok()).toBe(true)
    // The browser stays on the Org page. This independent request cannot
    // update its query cache except through the subscribed realtime topic.
    await expect(page.getByRole('link', { name: 'Test Agent, working' })).toBeVisible()
  } finally {
    expect((await update('idle')).ok()).toBe(true)
  }
})
