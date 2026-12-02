import { randomUUID } from 'node:crypto'
import { expect, test, type Page } from './fixtures'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? 'next').split('/').filter(Boolean).join('/')

async function openIntegrations(page: Page, query = '') {
  await page.goto(base.replace(/\/$/, '') + '/w/test-workspace/integrations' + query)
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Integrations', exact: true })).toBeVisible()
}

test('edits an MCP server and issues and revokes an AI Gateway key', async ({ page }, testInfo) => {
  test.setTimeout(150_000)
  await openIntegrations(page)
  if (testInfo.project.name === 'dark') await expect(page.locator('html')).toHaveClass('dark')
  else await expect(page.locator('html')).not.toHaveClass(/dark/)

  // A seeded server definition exercises both the card and the edit modal without egress.
  await page.getByRole('button', { name: /^MCP Servers/ }).click()
  const serverName = /^Reference MCP/
  await page.getByText(serverName).first().click()
  const server = page.getByRole('dialog', { name: 'Configure MCP Server' })
  const newName = `Reference MCP ${randomUUID().slice(0, 8)}`
  const serverNameInput = server.getByPlaceholder('e.g., Brave Search')
  await expect(serverNameInput).toHaveValue(serverName)
  await serverNameInput.fill(newName)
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
  await expect(gateway.getByText('Copy your API key now')).toBeVisible({ timeout: 45_000 })
  await page.keyboard.press('Escape')
  await expect(gateway).toBeHidden()
  await expect(page.getByText(keyName, { exact: true })).toBeVisible()
  await page.getByRole('button', { name: `Revoke ${keyName}` }).click()
  await expect(page.getByText(keyName, { exact: true })).toBeHidden()
})

test('opens a provider from a search link and saves its write-only credential on mobile', async ({ page }) => {
  test.setTimeout(150_000)
  await page.setViewportSize({ width: 390, height: 844 })
  await openIntegrations(page, '?q=tavily')
  await expect(page.getByRole('heading', { name: 'Search results for "tavily"' })).toBeVisible()

  const card = page.locator('[data-test="integration-card"]').filter({ hasText: 'Tavily Web' })
  await card.click()
  const modal = page.getByRole('dialog', { name: 'Configure Tavily Web' })
  await expect(modal.getByText('Integration Account', { exact: true })).toBeVisible()
  const credential = modal.locator('[data-test="integration-field-api_key"]')
  const token = 'fixture-web-provider-key'
  await credential.fill(token)
  await modal.getByRole('button', { name: 'Test Connection' }).click()
  await expect(modal.getByText('Connection successful', { exact: true })).toBeVisible()
  await modal.locator('[data-test="save-integration-config"]').click()
  await expect(modal).toBeHidden()

  await page.reload()
  await card.click()
  await expect(credential).toHaveAttribute('placeholder', 'Credential saved')
  await expect(credential).toHaveValue('')
})

test('configures memory and selects an embedding model after Ollama finishes the pull', async ({ page }, testInfo) => {
  test.setTimeout(150_000)
  if (testInfo.project.name === 'dark') await page.setViewportSize({ width: 390, height: 844 })
  const model = `fixture-embed-${randomUUID().slice(0, 8)}:latest`
  let downloaded = false
  await page.route(url => url.pathname.endsWith('/embedding-models'), route => route.fulfill({
    json: {
      data: [{
        id: `ollama:${model}`, provider: 'ollama', provider_name: 'Ollama',
        model, name: 'Test Embeddings', configured: true, type: 'local', downloaded,
        size: '32 MB', parameters: null, memory: null, dimensions: 384, context: 512, description: null,
      }],
      meta: { next_cursor: null, prev_cursor: null, has_more: false },
    },
  }))
  await page.route(url => url.pathname.endsWith('/ollama/status'), route => route.fulfill({
    json: { online: true, models: downloaded ? [model] : [] },
  }))
  await page.route(url => url.pathname.endsWith('/ollama/model-pulls'), async route => {
    expect(route.request().method()).toBe('POST')
    expect(route.request().postDataJSON()).toEqual({ model })
    downloaded = true
    await route.fulfill({
      contentType: 'text/event-stream',
      body: [
        'data: {"status":"pulling","percent":50}\n\n',
        'data: {"status":"success","done":true,"success":true}\n\n',
      ].join(''),
    })
  })

  await openIntegrations(page)
  await page.getByRole('button', { name: 'Memory', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Memory', exact: true })).toBeVisible()
  await expect(page.getByText('Summary Model', { exact: true })).toBeVisible()
  await expect(page.getByText('Search Reranking', { exact: true })).toBeVisible()
  await expect(page.getByText('Context Window Overrides', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: `Download embedding model ${model}` }).click()
  await expect(page.getByText('Ready', { exact: true }).first()).toBeVisible()
  await expect(page.getByText('Saved', { exact: true })).toBeVisible({ timeout: 45_000 })

  const compaction = page.getByRole('checkbox', { name: 'Enable conversation compaction' })
  const wasEnabled = await compaction.isChecked()
  const save = page.waitForResponse(response => response.request().method() === 'PATCH'
    && new URL(response.url()).pathname.endsWith('/memory/settings'), { timeout: 45_000 })
  await page.getByText('Enable conversation compaction', { exact: true }).click()
  const saved = await save
  expect(saved.ok()).toBe(true)
  expect(await saved.json()).toMatchObject({
    memory_embedding_model: `ollama:${model}`,
    memory_compaction_enabled: !wasEnabled,
  })

  await page.getByPlaceholder('model name', { exact: true }).fill(model)
  await page.getByPlaceholder('tokens', { exact: true }).fill('4096')
  const overrideSave = page.waitForResponse(response => response.request().method() === 'PATCH'
    && new URL(response.url()).pathname.endsWith('/memory/settings'), { timeout: 45_000 })
  await page.getByRole('button', { name: 'Add', exact: true }).click()
  expect(await (await overrideSave).json()).toMatchObject({ model_context_windows: { [model]: 4096 } })

  await page.reload()
  await expect(page.getByRole('heading', { name: 'Memory', exact: true })).toBeVisible()
  await expect(page.getByRole('radio', { name: `Use ${model} for embeddings` })).toBeChecked()
  await expect(page.getByRole('button', { name: `Remove context window override for ${model}` })).toBeVisible()
  if (wasEnabled) await expect(compaction).not.toBeChecked()
  else await expect(compaction).toBeChecked()
})
