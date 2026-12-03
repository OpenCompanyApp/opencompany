import { expect, test, type Page } from './fixtures'
import type { components } from '../src/api/schema'

type Approval = components['schemas']['WorkApproval']
const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? '/').split('/').filter(Boolean).join('/')
const workspaceUrl = base.replace(/\/$/, '') + '/w/test-workspace'
const timestamp = '2026-12-03T10:00:00.000Z'
const approvalId = '1047d7a2-4763-49ea-bc49-8e035730eb99'
const requester = { id: 'requester', type: 'agent', name: 'Review Agent', avatar_url: null, agent_type: null, status: null } as const
const approval = {
  id: approvalId, title: 'Review publication access', type: 'access', status: 'pending', required_approvals: 2, decisions: [],
  description: null, amount: null, requester_id: requester.id, requester,
  responder_id: null, responder: null, channel_id: 'chat-e2e-lobby',
  created_at: timestamp, responded_at: null, expires_at: null, source: null,
  subject: null, scope: null, details: null, can_resolve: true, purge: null, trash: null,
} satisfies Approval
const meta = { next_cursor: null, prev_cursor: null, has_more: false }

async function login(page: Page, destination: string) {
  await page.goto(workspaceUrl + destination)
  await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
  await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
  await page.getByRole('button', { name: 'Log in', exact: true }).click()
}

test('a human decision keeps a partially approved card open in Chat and Work', async ({ page }) => {
  let current: Approval = approval
  // Only quorum responses are simulated. Authentication and the lobby are
  // real on both backend jobs. The next eligible viewer receives can_resolve.
  await page.route(/\/channels\/chat-e2e-lobby\/approval-cards(\?|$)/, route => {
    const { id, status, title, type, description, amount, can_resolve, required_approvals, decisions } = current
    return route.fulfill({ json: { data: [{ id, status, title, type, description, requester: { ...requester, presence: null }, amount, can_resolve, required_approvals, decisions, created_at: timestamp }], meta } })
  })
  await page.route(`**/approvals/${approvalId}/decide`, async route => {
    expect(route.request().postDataJSON()).toEqual({ decision: 'approved' })
    current = {
      ...approval, status: 'partially_approved', can_resolve: false,
      decisions: [{ actor: { id: 'first-human', type: 'human', name: 'First reviewer', avatar_url: null }, decision: 'approved', decided_at: timestamp }],
    }
    await route.fulfill({ json: current })
  })
  await page.route(`**/approvals/${approvalId}`, route => route.fulfill({ json: current }))
  await page.route(/\/api\/v1\/workspaces\/[^/]+\/approvals(?:\?|$)/, route => {
    const status = new URL(route.request().url()).searchParams.get('status')
    return route.fulfill({ json: { data: [current].filter(item => !status || item.status === status), meta } })
  })
  await page.route('**/api/v1/workspaces/*/approvals/counts', route => route.fulfill({
    json: { total: 1, pending: 0, partially_approved: 1, approved: 0, rejected: 0, expired: 0 },
  }))

  await login(page, '/chat?channel=chat-e2e-lobby')
  const card = page.getByRole('article').filter({ has: page.getByRole('heading', { name: approval.title }) })
  await expect(card).toContainText('0 of 2 approvals')
  await card.getByRole('button', { name: 'Approve', exact: true }).click()
  await expect(card).toContainText('1 of 2 approvals')
  await expect(card).toContainText('Waiting for 1 more')
  await expect(card.getByRole('button', { name: 'Approve', exact: true })).toHaveCount(0)

  current = { ...current, can_resolve: true }
  await page.getByRole('link', { name: 'Approvals', exact: true }).click()
  await page.getByRole('button', { name: 'Partially approved 1' }).click()
  const row = page.getByRole('article').filter({ hasText: approval.title })
  await expect(row).toContainText('Approved by First reviewer')
  await expect(row.getByRole('button', { name: 'Approve', exact: true })).toBeVisible()
  await row.getByRole('link', { name: approval.title }).click()
  await expect(page.getByText('Waiting for 1 more', { exact: false })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Approve', exact: true })).toBeVisible()
})

test('a Company trash proposal links to review and leaves the table live', async ({ page }) => {
  const tableName = 'Reference Inventory'
  let proposed: Approval
  // Stub the Company DELETE response while real list and detail content still
  // use the seeded backend. Verify the initiating intent carries a replay key.
  await page.route(/\/api\/v1\/workspaces\/[^/]+\/tables\/[^/?]+$/, async route => {
    if (route.request().method() !== 'DELETE') return route.fallback()
    expect(route.request().headers()['idempotency-key']).toBeTruthy()
    const url = new URL(route.request().url())
    const tableId = url.pathname.split('/').at(-1)!
    const workspaceId = url.pathname.split('/')[4]!
    const approvalUrl = `/api/v1/workspaces/${workspaceId}/approvals/${approvalId}`
    proposed = {
      ...approval, title: `Move ${tableName} to trash`, type: 'trash',
      required_approvals: 1, can_resolve: false, channel_id: null,
      trash: { area: 'tables', item_id: tableId, item_name: tableName, item_count: 1, location: null },
    }
    await route.fulfill({ status: 202, json: {
      approval: proposed, approval_url: approvalUrl, decision_url: approvalUrl + '/decide',
      approver_roles: ['owner', 'admin', 'approver'], watch_channel: `workspace.${workspaceId}.approvals`,
    } })
  })
  await page.route(`**/approvals/${approvalId}`, route => route.fulfill({ json: proposed }))
  await login(page, '/tables')

  const table = page.getByRole('link', { name: new RegExp(tableName) }).first()
  await table.hover()
  await table.locator('..').getByRole('button').click()
  await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
  await page.getByRole('button', { name: 'Move to trash', exact: true }).click()
  await expect(page.getByText('Trash pending approval', { exact: true })).toBeVisible()
  await expect(table).toBeVisible()
  await page.getByRole('link', { name: 'View approval' }).click()
  await expect(page.getByRole('region', { name: 'Trash proposal scope' })).toContainText('Tables · 1 item')
  await expect(page.getByRole('heading', { name: proposed!.title })).toBeVisible()
})
