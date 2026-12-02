import type { PresenceMember } from '../../topics'
import { isEventType, isId, isObject, type Envelope, type Update, type WireTopic } from './wire'

function id(value: unknown): string {
    if (!isId(value)) throw new Error('Invalid stream topic selector.')
    return value
}

/**
 * The two workspace-wide aliases are still used by the SPA shell. Every wire
 * topic otherwise uses the contract name and encodes its selector explicitly.
 * Workspace and notification recipient are authenticated context on the wire.
 */
export function wireTopic(topic: string, params: object): WireTopic {
    const selectors = params as Record<string, unknown>
    switch (topic) {
        case 'chat.message.created':
        case 'chat.typing':
        case 'chat.reply.stream':
            return { name: topic, channel_id: id(selectors.channelId) }
        case 'task.updated':
        case 'workspace.task.updated':
            return selectors.taskId == null
                ? { name: 'task.updated' }
                : { name: 'task.updated', task_id: id(selectors.taskId) }
        case 'approval.updated':
            return selectors.approvalId == null
                ? { name: topic }
                : { name: topic, approval_id: id(selectors.approvalId) }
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
            receive({ id: payload.id, status: payload.status, currentTask: payload.current_task })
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
