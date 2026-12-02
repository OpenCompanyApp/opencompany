import type { PresenceMember } from '../../topics'
import { isEventType, isId, isObject, type Envelope, type Update, type WireTopic } from './wire'

function id(value: unknown): string {
    if (!isId(value)) throw new Error('Invalid stream topic selector.')
    return value
}

/**
 * Existing area topic names are aliases for exact v1 selectors. The Rust
 * gateway sees the protocol topic vocabulary and never a Reverb channel.
 * Workspace and notification recipient are authenticated context on the wire.
 */
const replyAliases = new Map<string, Update['kind']>([
    ['message.stream.start', 'stream_start'],
    ['message.text.start', 'text_start'],
    ['message.text.delta', 'text_delta'],
    ['message.text.end', 'text_end'],
    ['message.stream.end', 'stream_end'],
    ['message.stream.failed', 'stream_failed'],
])

export function wireTopic(topic: string, params: object): WireTopic {
    const selectors = params as Record<string, unknown>
    if (replyAliases.has(topic)) return { name: 'chat.reply.stream', channel_id: id(selectors.channelId) }
    switch (topic) {
        case 'message.created':
            return { name: 'chat.message.created', channel_id: id(selectors.channelId) }
        case 'message.updated':
        case 'message.deleted':
            id(selectors.channelId)
            return { name: 'workspace.event', event_type: topic }
        case 'channel.typing':
            return { name: 'chat.typing', channel_id: id(selectors.channelId) }
        case 'chat.message.created':
        case 'chat.typing':
        case 'chat.reply.stream':
            return { name: topic, channel_id: id(selectors.channelId) }
        case 'task.updated':
        case 'workspace.task.updated':
            return selectors.taskId == null
                ? { name: 'task.updated' }
                : { name: 'task.updated', task_id: id(selectors.taskId) }
        case 'workspace.approval.updated':
        case 'approval.updated':
            return selectors.approvalId == null
                ? { name: 'approval.updated' }
                : { name: 'approval.updated', approval_id: id(selectors.approvalId) }
        case 'workspace.agent.updated':
            return { name: 'workspace.event', event_type: 'agent.updated' }
        case 'workspace.agent.status':
            return { name: 'agent.status.updated' }
        case 'agent.status.updated':
        case 'workspace.presence':
        case 'notification.created':
        case 'object.changed':
            return { name: topic }
        case 'run.updated':
            return { name: topic, run_id: id(selectors.runId) }
        case 'change_set.updated':
            return { name: topic, change_set_id: id(selectors.changeSetId) }
        case 'computer.frame':
            return { name: topic, computer_id: id(selectors.computerId) }
        case 'workspace.event':
            if (!isEventType(selectors.eventType)) throw new Error('Invalid stream event type selector.')
            return { name: topic, event_type: selectors.eventType }
        default:
            throw new Error('Unsupported realtime topic.')
    }
}

export function acceptsUpdate(topic: WireTopic['name'], kind: Update['kind']): boolean {
    switch (topic) {
        case 'chat.typing': return kind === 'typing'
        case 'chat.reply.stream':
            return kind === 'stream_start' || kind === 'stream_end' || kind === 'stream_failed'
                || kind === 'text_start' || kind === 'text_delta' || kind === 'text_end' || kind === 'reasoning_delta'
        case 'workspace.presence': return kind === 'presence_snapshot' || kind === 'presence_upsert' || kind === 'presence_remove'
        case 'computer.frame': return kind === 'frame_ready'
        default: return false
    }
}

export const isDurable = (topic: WireTopic) =>
    topic.name !== 'chat.typing' && topic.name !== 'chat.reply.stream'
    && topic.name !== 'workspace.presence' && topic.name !== 'computer.frame'

const nullableString = (value: unknown): value is string | null => value === null || typeof value === 'string'

/**
 * Existing shell handlers accept the interim DTO. Only patch from a complete,
 * recognized summary. A reference-only or unfamiliar event requests an API
 * refresh through the same callback used for recovering snapshots.
 */
export function deliverEvent(topic: WireTopic, event: Envelope, receive: (event: unknown) => void, refresh: () => void) {
    const payload = event.payload
    if (topic.name === 'agent.status.updated') {
        if (event.type === topic.name && isObject(payload) && isId(payload.id)
            && nullableString(payload.status) && nullableString(payload.current_task)) {
            receive({ id: payload.id, status: payload.status, current_task: payload.current_task })
        } else refresh()
        return
    }

    if (topic.name === 'task.updated') {
        const task = isObject(payload) && payload.task
        if (event.type.startsWith('task.') && isObject(task) && isId(task.id)
            && typeof task.status === 'string' && typeof task.title === 'string' && nullableString(task.parent_task_id)) {
            const action = event.type.slice('task.'.length)
            receive({ action, task: { id: task.id, status: task.status, title: task.title, parentTaskId: task.parent_task_id } })
        } else refresh()
        return
    }

    // New topic families can use the authorized envelope, even when it carries
    // only a reference. Area ports own their public topic and handler types.
    receive(event)
}

type WireMember = Extract<Update, { kind: 'presence_upsert' }>['member']

export function presenceMember({ user_id, name, presence }: WireMember): PresenceMember {
    if (presence === 'online' || presence === 'away' || presence === 'busy' || presence === 'offline') {
        return { id: user_id, name, presence }
    }
    return { id: user_id, name }
}

/**
 * Area handlers retain their existing DTOs. Chat reply aliases are filters
 * over one preview lane, so all callbacks observe the same sequence and
 * the same run and segment correlation.
 */
export function projectTopicPayload(
    name: string,
    params: object,
    eventName: string,
    value: unknown,
    receive: (event: unknown) => void,
    refresh: () => void,
) {
    const scope = params as Record<string, unknown>
    const reply = replyAliases.get(name)
    if (reply) {
        if (!isObject(value) || (value.kind !== reply && !(reply === 'stream_start' && value.kind === 'stream_reset'))) return
        receive({
            id: `${value.stream_id}-${value.seq ?? 'reset'}`,
            invocation_id: value.stream_id,
            run_id: value.run_id,
            channel_id: scope.channelId,
            agent_id: value.agent_id,
            ...('segment_id' in value ? { message_id: value.segment_id } : {}),
            ...('delta' in value ? { delta: value.delta } : {}),
        })
    } else if (name === 'channel.typing' && isObject(value)) {
        receive({ channel_id: scope.channelId, user_id: value.userId, is_typing: value.isTyping })
    } else if ((name === 'message.created' || name === 'message.updated' || name === 'message.deleted') && isObject(value)) {
        const payload = isObject(value.payload) ? value.payload : {}
        const channelId = name === 'message.created' ? scope.channelId : payload.channel_id
        const messageId = payload.message_id ?? value.subject
        if (!isId(channelId) || !isId(messageId)) refresh()
        else if (channelId === scope.channelId) receive({ channel_id: channelId, message_id: messageId })
    } else if (name === 'workspace.agent.updated' && isObject(value)) {
        const payload = value.payload
        if (value.type === 'agent.updated' && isObject(payload) && isId(payload.id)) receive({ id: payload.id })
        else refresh()
    } else if (name === 'workspace.approval.updated' && isObject(value)) {
        const approval = isObject(value.payload) && value.payload.approval
        const action = value.type === 'approval.created' ? 'created' : value.type === 'approval.resolved' ? 'resolved' : undefined
        if (action && isObject(approval) && isId(approval.id)
            && (approval.status === 'pending' || approval.status === 'approved' || approval.status === 'rejected')) {
            receive({ action, approval: { id: approval.id, status: approval.status, workspace_id: value.workspace_id } })
        } else refresh()
    } else if (name === 'notification.created' && isObject(value)) {
        const notification = isObject(value.payload) && value.payload.notification
        if (isObject(notification) && isId(notification.id) && isId(notification.workspace_id)) receive({ notification })
        else refresh()
    } else if (eventName === '.task.updated' && isObject(value) && isObject(value.task)) {
        const { parentTaskId, ...task } = value.task
        receive({ action: value.action, task: { ...task, parent_task_id: parentTaskId } })
    } else receive(value)
}
