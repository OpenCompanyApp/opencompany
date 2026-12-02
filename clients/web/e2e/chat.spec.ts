import { randomUUID } from 'node:crypto'
import { expect, test } from './fixtures'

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

test('renders versioned stream frames through the chat subscription', async ({ page }) => {
    const channel = 'private-chat.chat-e2e-lobby'
    const key = 'chat-e2e-reverb-key'
    let sendFrame: ((event: string, data: object) => void) | undefined

    // Only the socket is controlled by the test. Authentication, seeded
    // history and channel selection still go through the running backend.
    await page.route('**/api/v1/client-config', async route => {
        const response = await route.fetch()
        const config = await response.json()
        const origin = new URL(response.url())
        config.realtime = {
            driver: 'reverb',
            key,
            host: origin.hostname,
            port: Number(origin.port || (origin.protocol === 'https:' ? 443 : 80)),
            scheme: origin.protocol === 'https:' ? 'https' : 'http',
            auth_endpoint: '/api/v1/realtime/auth',
        }
        await route.fulfill({ json: config })
    })
    await page.route('**/api/v1/realtime/auth', route => route.fulfill({ json: { auth: `${key}:fixture-signature` } }))
    await page.routeWebSocket(new RegExp(`/app/${key}\\?`), socket => {
        const send = (event: string, data: object, topic?: string) =>
            socket.send(JSON.stringify({ event, data: JSON.stringify(data), channel: topic }))

        socket.onMessage(raw => {
            const { event, data } = JSON.parse(String(raw))
            if (event === 'pusher:ping') send('pusher:pong', {})
            if (event === 'pusher:subscribe') {
                const presence = data.channel.startsWith('presence-')
                send('pusher_internal:subscription_succeeded', presence ? { presence: { count: 0, hash: {} } } : {}, data.channel)
                if (data.channel === channel) sendFrame = (name, payload) => send(name, payload, channel)
            }
        })
        send('pusher:connection_established', { socket_id: '123.456', activity_timeout: 120 })
    })

    await page.goto(spa('/w/test-workspace/chat?channel=chat-e2e-lobby'))
    await page.getByLabel('Email', { exact: true }).fill('owner@example.test')
    await page.getByLabel('Password', { exact: true }).fill('Fixture-password-2026')
    await page.getByRole('button', { name: 'Log in', exact: true }).click()
    await expect(page.getByRole('heading', { name: 'chat-lobby' })).toBeVisible()
    await expect.poll(() => !!sendFrame).toBe(true)

    const frame = {
        invocation_id: 'fixture-invocation',
        run_id: 'fixture-run',
        channel_id: 'chat-e2e-lobby',
        agent_id: 'fixture-agent',
        message_id: 'fixture-text',
    }
    sendFrame?.('message.stream.start', { ...frame, id: 'start' })
    sendFrame?.('message.text.start', { ...frame, id: 'text-start' })
    sendFrame?.('message.text.delta', { ...frame, id: 'delta-1', delta: 'Hello from the ' })
    sendFrame?.('message.text.delta', { ...frame, id: 'delta-2', delta: 'agent stream.' })
    await expect(page.getByText('Hello from the agent stream.')).toBeVisible()
    sendFrame?.('message.text.end', { ...frame, id: 'text-end' })
    sendFrame?.('message.stream.end', { ...frame, id: 'end' })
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
        response.request().method() === 'POST' && response.url().endsWith('/decision'),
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
