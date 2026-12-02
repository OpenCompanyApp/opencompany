/** Browser codec for tests/conformance/stream/schema. Lane and fence checks belong to the transport. */
export const protocol = 'opencompany.stream/v1'
export const wsProtocol = 'opencompany.stream.v1'
export const maxFrameBytes = 64 * 1024
export const utf8 = new TextEncoder()

export type WireTopic =
    | { name: 'chat.message.created' | 'chat.typing' | 'chat.reply.stream'; channel_id: string }
    | { name: 'task.updated'; task_id?: string }
    | { name: 'approval.updated'; approval_id?: string }
    | { name: 'workspace.presence' | 'agent.status.updated' | 'notification.created' | 'object.changed' }
    | { name: 'run.updated'; run_id: string }
    | { name: 'change_set.updated'; change_set_id: string }
    | { name: 'computer.frame'; computer_id: string }
    | { name: 'workspace.event'; event_type: string }

export type Command =
    | { type: 'subscribe'; subscription_id: string; topic: WireTopic; after?: string }
    | { type: 'unsubscribe'; subscription_id: string }
    | { type: 'pong'; nonce: string }

export interface Envelope {
    id: string
    workspace_id: string
    type: string
    source: string
    source_ref?: string | null
    subject?: string | null
    actor: { type: string; id?: string | null }
    occurred_at: string
    recorded_at: string
    idempotency_key?: string | null
    payload?: unknown
    causality_id: string
    depth: number
    parent_event_id?: string | null
    run_id?: string | null
}

type Entry = { cursor: string; event: Envelope }
type Member = { user_id: string; name: string; presence: string }
export type Update =
    | { kind: 'stream_start'; run_id: string; agent_id: string }
    | { kind: 'text_start' | 'text_end'; segment_id: string }
    | { kind: 'text_delta' | 'reasoning_delta'; segment_id: string; delta: string }
    | { kind: 'stream_end' | 'stream_failed' }
    | { kind: 'typing'; user_id: string; user_name: string; is_typing: boolean }
    | { kind: 'presence_snapshot'; members: Member[]; complete: boolean }
    | { kind: 'presence_upsert'; member: Member }
    | { kind: 'presence_remove'; user_id: string }
    | { kind: 'frame_ready'; frame_id: string }

type Lane = { subscription_id: string }
export type DurableFrame = Lane & ({ type: 'event' } & Entry | { type: 'checkpoint'; cursor: string })
export type EphemeralFrame = Lane & { type: 'ephemeral'; stream_id: string; seq: number; update: Update }
export type ErrorFrame = {
    type: 'error'
    code: keyof typeof errorActions
    message: string
    action: typeof errorActions[keyof typeof errorActions]
    subscription_id?: string | null
}
export type ServerFrame =
    | { type: 'hello'; protocol: typeof protocol; workspace_id: string; connection_id: string; heartbeat_interval_ms: number; heartbeat_timeout_ms: number }
    | { type: 'ping'; nonce: string }
    | (Lane & { type: 'subscribed'; through?: string | null })
    | (Lane & { type: 'unsubscribed' })
    | DurableFrame | EphemeralFrame | ErrorFrame

const errorActions = {
    unsupported_version: 'upgrade_client',
    invalid_frame: 'none',
    frame_too_large: 'none',
    unauthorized: 'refresh_credentials',
    forbidden: 'none',
    invalid_cursor: 'resnapshot',
    cursor_expired: 'resnapshot',
    duplicate_subscription: 'none',
    unknown_subscription: 'none',
    subscription_limit: 'none',
    rate_limited: 'none',
    slow_consumer: 'reconnect',
    gap: 'reconnect',
    heartbeat_timeout: 'reconnect',
    unavailable: 'reconnect',
} as const

export const isObject = (value: unknown): value is Record<string, unknown> =>
    typeof value === 'object' && value !== null && !Array.isArray(value)

const isString = (value: unknown): value is string => typeof value === 'string'
const isBoolean = (value: unknown): value is boolean => typeof value === 'boolean'
const matches = (value: unknown, pattern: RegExp, max: number): value is string =>
    isString(value) && value.length <= max && pattern.test(value)
export const isId = (value: unknown): value is string => matches(value, /^[A-Za-z0-9][A-Za-z0-9_-]*(?![\s\S])/, 128)
export const isEventType = (value: unknown): value is string => matches(value, /^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+(?![\s\S])/, 128)
const isCursor = (value: unknown): value is string => matches(value, /^v1\.[a-f0-9]{32}\.[a-f0-9]{16}$/, 52)
function isTimestamp(value: unknown): boolean {
    if (!matches(value, /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?Z(?![\s\S])/, 30)) return false
    const time = Date.parse(value)
    // Date.parse normalizes some invalid fields, such as February 30.
    return Number.isFinite(time) && new Date(time).toISOString().slice(0, 19) === value.slice(0, 19)
}
const isUint32 = (value: unknown, min = 1): value is number =>
    typeof value === 'number' && Number.isInteger(value) && value >= min && value <= 0xffffffff
const optional = (value: unknown, validate: (input: unknown) => boolean): boolean =>
    value === undefined || value === null || validate(value)

const actorTypes = new Set(['human', 'agent', 'connection', 'system', 'form_visitor', 'host'])

function isEntry(value: unknown): value is Entry {
    if (!isObject(value) || !isCursor(value.cursor) || !isObject(value.event)) return false
    const event = value.event
    return isId(event.id) && isId(event.workspace_id) && isEventType(event.type) && isId(event.source)
        && isObject(event.actor) && isString(event.actor.type) && actorTypes.has(event.actor.type) && optional(event.actor.id, isId)
        && isTimestamp(event.occurred_at) && isTimestamp(event.recorded_at)
        && isId(event.causality_id) && isUint32(event.depth, 0)
        && optional(event.source_ref, isId) && optional(event.subject, isString)
        && optional(event.idempotency_key, isString) && optional(event.parent_event_id, isId) && optional(event.run_id, isId)
}

function isMember(value: unknown): value is Member {
    return isObject(value) && isId(value.user_id) && isString(value.name) && isId(value.presence)
}

function isUpdate(value: unknown): value is Update {
    if (!isObject(value)) return false
    switch (value.kind) {
        case 'stream_start': return isId(value.run_id) && isId(value.agent_id)
        case 'text_start':
        case 'text_end': return isId(value.segment_id)
        case 'text_delta':
        case 'reasoning_delta': return isId(value.segment_id) && isString(value.delta)
        case 'stream_end':
        case 'stream_failed': return true
        case 'typing': return isId(value.user_id) && isString(value.user_name) && isBoolean(value.is_typing)
        case 'presence_snapshot': return isBoolean(value.complete) && Array.isArray(value.members) && value.members.every(isMember)
        case 'presence_upsert': return isMember(value.member)
        case 'presence_remove': return isId(value.user_id)
        case 'frame_ready': return isId(value.frame_id)
        default: return false
    }
}

function isServerFrame(value: unknown): value is ServerFrame {
    if (!isObject(value)) return false
    switch (value.type) {
        case 'hello': return value.protocol === protocol && isId(value.workspace_id) && isId(value.connection_id)
            && isUint32(value.heartbeat_interval_ms) && isUint32(value.heartbeat_timeout_ms)
        case 'subscribed': return isId(value.subscription_id) && optional(value.through, isCursor)
        case 'unsubscribed': return isId(value.subscription_id)
        case 'event': return isId(value.subscription_id) && isEntry(value)
        case 'checkpoint': return isId(value.subscription_id) && isCursor(value.cursor)
        case 'ephemeral': return isId(value.subscription_id) && isId(value.stream_id) && isUint32(value.seq) && isUpdate(value.update)
        case 'ping': return isId(value.nonce)
        case 'error': return isString(value.code) && Object.hasOwn(errorActions, value.code)
            && value.action === errorActions[value.code as ErrorFrame['code']]
            && isString(value.message) && optional(value.subscription_id, isId)
        default: return false
    }
}

/** Both browser transports supply a single text frame. Reject unknown frame variants and binary data. */
export function parseFrame(data: unknown): { frame: ServerFrame; bytes: number } {
    if (!isString(data) || data.length > maxFrameBytes) throw new Error('Invalid stream frame size or encoding.')
    const bytes = utf8.encode(data).byteLength
    if (bytes > maxFrameBytes) throw new Error('Stream frame exceeds 64 KiB.')
    const frame: unknown = JSON.parse(data)
    if (!isServerFrame(frame)) throw new Error('Invalid stream frame.')
    return { frame, bytes }
}

type EventPage = {
    data: Entry[]
    meta: { next_cursor: string | null; prev_cursor: null; has_more: boolean; through: string }
}

export function isEventPage(value: unknown): value is EventPage {
    if (!isObject(value) || !isObject(value.meta) || !Array.isArray(value.data)
        || value.data.length > 100 || !value.data.every(isEntry)) return false
    const meta = value.meta
    return meta.prev_cursor === null && isCursor(meta.through)
        && (meta.has_more === true ? isCursor(meta.next_cursor) : meta.has_more === false && meta.next_cursor === null)
}

/** The wire guarantees lexical order only inside one log generation. */
export const sameGeneration = (a: string, b: string) => a.slice(0, 35) === b.slice(0, 35)
