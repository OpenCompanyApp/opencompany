import { randomUUID } from 'node:crypto'
import { isDurable } from '../src/realtime/transports/stream/topics'
import { protocol, type Command, type EphemeralFrame, type ServerFrame } from '../src/realtime/transports/stream/wire'
import { expect, test } from './fixtures'

const base = '/' + (process.env.E2E_SPA_BASE_PATH ?? '/').split('/').filter(Boolean).join('/')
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

test('renders versioned stream frames through the chat subscription', async ({ page }) => {
    let sendFrame: ((update: EphemeralFrame['update']) => void) | undefined

    // Keep login, client config, history and channel selection on Avok.
    // Mock only the stream connection so the test controls preview timing.
    await page.routeWebSocket(/\/api\/v1\/workspaces\/[^/]+\/stream$/, socket => {
        const send = (frame: ServerFrame) => socket.send(JSON.stringify(frame))
        const workspaceId = new URL(socket.url()).pathname.split('/')[4]
        send({
            type: 'hello',
            protocol,
            workspace_id: workspaceId,
            connection_id: 'chat-e2e-stream',
            heartbeat_interval_ms: 30_000,
            heartbeat_timeout_ms: 10_000,
        })
        socket.onMessage(raw => {
            const command = JSON.parse(String(raw)) as Command
            if (command.type === 'unsubscribe') {
                send({ type: 'unsubscribed', subscription_id: command.subscription_id })
            }
            if (command.type !== 'subscribe') return

            const { subscription_id, topic } = command
            send({
                type: 'subscribed',
                subscription_id,
                through: isDurable(topic) ? 'v1.00000000000000000000000000000000.0000000000000000' : null,
            })
            if (topic.name === 'chat.reply.stream' && topic.channel_id === 'chat-e2e-lobby') {
                let seq = 0
                sendFrame = update => send({
                    type: 'ephemeral', subscription_id, stream_id: 'fixture-preview', seq: ++seq, update,
                })
            }
        })
    })

    await page.goto(spa('/w/test-workspace/chat?channel=chat-e2e-lobby'))
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()
    await expect(page.getByRole('heading', { name: 'chat-lobby' })).toBeVisible()
    await expect.poll(() => !!sendFrame).toBe(true)

    sendFrame?.({ kind: 'stream_start', run_id: 'fixture-run', agent_id: 'fixture-agent' })
    sendFrame?.({ kind: 'text_start', segment_id: 'fixture-text' })
    sendFrame?.({ kind: 'text_delta', segment_id: 'fixture-text', delta: 'Hello from the ' })
    sendFrame?.({ kind: 'text_delta', segment_id: 'fixture-text', delta: 'agent stream.' })
    await expect(page.getByText('Hello from the agent stream.')).toBeVisible()
    sendFrame?.({ kind: 'text_end', segment_id: 'fixture-text' })
    sendFrame?.({ kind: 'stream_end' })
    await expect(page.getByText('Hello from the agent stream.')).toHaveCount(1)
})

test('approves inline and shows the decision in Work', async ({ page }, testInfo) => {
    await page.goto(spa('/w/test-workspace/chat?channel=chat-e2e-lobby'))
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()

    const title = `Review chat request (${testInfo.project.name})`
    const card = page.getByRole('article').filter({ has: page.getByRole('heading', { name: title }) })
    await expect(card).toBeVisible()
    if (testInfo.project.name === 'dark') {
        await expect(page.locator('html')).toHaveClass(/dark/)
    }
    await expect(card.locator('svg[data-testid="approval-warning-icon"] path')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Copy', exact: true }).first().locator('svg path')).toBeVisible()
    const detail = await card.getByRole('link', { name: 'Open approval' }).getAttribute('href')
    const decision = page.waitForResponse(response =>
        response.request().method() === 'POST' && response.url().endsWith('/decide'),
    )
    await card.getByRole('button', { name: 'Approve', exact: true }).click()
    const response = await decision
    expect(response.ok()).toBe(true)
    expect(await response.json()).toMatchObject({ title, status: 'approved', can_resolve: false })
    await expect(card).toHaveCount(0)

    expect(detail).toBeTruthy()
    await page.goto(detail!)
    await expect(page.getByRole('heading', { name: title })).toBeVisible()
    await expect(page.getByText('Approved', { exact: true }).first()).toBeVisible()
    await page.reload()
    await expect(page.getByRole('heading', { name: title })).toBeVisible()
    await page.goto(spa('/w/test-workspace/approvals/93e8d303-a1e8-415b-89b8-3d66fbbd73b6'))
    await expect(page.getByText('Approval not found or failed to load.')).toBeVisible()
})
