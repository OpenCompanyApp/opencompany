import type { components } from '@/api/schema'
import type { PresenceStatus } from '@/types'

export interface PresenceMember {
    id: string
    name?: string
    presence?: PresenceStatus | null
}

export type PresenceEvent =
    | { type: 'snapshot'; members: PresenceMember[] }
    | { type: 'joined' | 'updated'; member: PresenceMember }
    | { type: 'left'; id: string }

export interface AgentStatusEvent {
    id: string
    status: string | null
    current_task: string | null
}

interface WorkRefreshEvent { refresh: true }

interface ChatScope { channelId: string }
export interface ChatMessageEvent { channel_id: string; message_id: string }
export interface ChatTypingEvent { channel_id: string; user_id: string; is_typing: boolean }
export interface ChatStreamEvent {
    id: string
    invocation_id: string
    run_id: string
    channel_id: string
    agent_id: string
}
export interface ChatTextEvent extends ChatStreamEvent { message_id: string }
export interface ChatDeltaEvent extends ChatTextEvent { delta: string }

/**
 * The typed topic registry. Each entry only fixes the selector parameters a
 * subscriber passes and the payload shape its handler receives; how a topic
 * reaches the wire is owned by the transport (`transports/stream/topics.ts`
 * maps every topic onto the `opencompany.stream/v1` vocabulary). Keep this
 * file transport-neutral: no channel names or broadcaster event strings.
 */
function topic<Params, Event>() {
    return { params: undefined as Params | undefined, payload: undefined as Event | undefined }
}

interface WorkspaceScope { workspaceId: string }

export const topics = {
    'workspace.agent.updated': topic<WorkspaceScope, { id: string }>(),
    'channel.typing': topic<ChatScope, ChatTypingEvent>(),
    'message.created': topic<ChatScope, ChatMessageEvent>(),
    'message.updated': topic<ChatScope, ChatMessageEvent>(),
    'message.deleted': topic<ChatScope, ChatMessageEvent>(),
    'message.stream.start': topic<ChatScope, ChatStreamEvent>(),
    'message.text.start': topic<ChatScope, ChatTextEvent>(),
    'message.text.delta': topic<ChatScope, ChatDeltaEvent>(),
    'message.text.end': topic<ChatScope, ChatTextEvent>(),
    'message.stream.end': topic<ChatScope, ChatStreamEvent>(),
    'message.stream.failed': topic<ChatScope, ChatStreamEvent>(),
    'workspace.agent.status': topic<WorkspaceScope, AgentStatusEvent>(),
    'workspace.task.updated': topic<WorkspaceScope, WorkRefreshEvent>(),
    'task.updated': topic<{ taskId: string }, WorkRefreshEvent>(),
    'workspace.approval.updated': topic<WorkspaceScope, WorkRefreshEvent>(),
    'notification.created': topic<{ userId: string }, { notification: components['schemas']['InboxNotification'] }>(),
    'workspace.presence': topic<WorkspaceScope, PresenceEvent>(),
}

export type Topic = keyof typeof topics
export type TopicParams<T extends Topic> = NonNullable<(typeof topics)[T]['params']>
export type TopicEvent<T extends Topic> = NonNullable<(typeof topics)[T]['payload']>
