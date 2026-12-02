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

interface TaskEvent {
    action: string
    task: { id: string; status: string; title: string; parent_task_id: string | null }
}

interface ApprovalEvent {
    action: 'created' | 'resolved'
    approval: { id: string; workspace_id: string; status: 'pending' | 'approved' | 'rejected' }
}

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

function privateTopic<Params, Event>(channel: (params: Params) => string, event: string) {
    return { kind: 'private' as const, channel, event, payload: undefined as Event | undefined }
}

const chatChannel = ({ channelId }: ChatScope) => `chat.${channelId}`

export const topics = {
    'workspace.agent.updated': privateTopic<{ workspaceId: string }, { id: string }>(
        ({ workspaceId }) => `workspace.${workspaceId}.agents`, '.agent.updated',
    ),
    'channel.typing': privateTopic<ChatScope, ChatTypingEvent>(chatChannel, '.channel.typing'),
    'message.created': privateTopic<ChatScope, ChatMessageEvent>(chatChannel, '.message.created'),
    'message.updated': privateTopic<ChatScope, ChatMessageEvent>(chatChannel, '.message.updated'),
    'message.deleted': privateTopic<ChatScope, ChatMessageEvent>(chatChannel, '.message.deleted'),
    'message.stream.start': privateTopic<ChatScope, ChatStreamEvent>(chatChannel, '.message.stream.start'),
    'message.text.start': privateTopic<ChatScope, ChatTextEvent>(chatChannel, '.message.text.start'),
    'message.text.delta': privateTopic<ChatScope, ChatDeltaEvent>(chatChannel, '.message.text.delta'),
    'message.text.end': privateTopic<ChatScope, ChatTextEvent>(chatChannel, '.message.text.end'),
    'message.stream.end': privateTopic<ChatScope, ChatStreamEvent>(chatChannel, '.message.stream.end'),
    'message.stream.failed': privateTopic<ChatScope, ChatStreamEvent>(chatChannel, '.message.stream.failed'),
    'workspace.agent.status': privateTopic<{ workspaceId: string }, AgentStatusEvent>(
        ({ workspaceId }) => `workspace.${workspaceId}.agents`, '.agent.status.updated',
    ),
    'workspace.task.updated': privateTopic<{ workspaceId: string }, TaskEvent>(
        ({ workspaceId }) => `workspace.${workspaceId}.tasks`, '.task.updated',
    ),
    'task.updated': privateTopic<{ taskId: string }, TaskEvent>(
        ({ taskId }) => `task.${taskId}`, '.task.updated',
    ),
    'workspace.approval.updated': privateTopic<{ workspaceId: string }, ApprovalEvent>(
        ({ workspaceId }) => `workspace.${workspaceId}.approvals`, '.approval.updated',
    ),
    'notification.created': privateTopic<{ userId: string }, { notification: components['schemas']['InboxNotification'] }>(
        ({ userId }) => `notifications.${userId}`, '.notification.created',
    ),
    'workspace.presence': {
        kind: 'presence' as const,
        channel: ({ workspaceId }: { workspaceId: string }) => `workspace.${workspaceId}.online`,
        event: 'person.presence_updated',
        payload: undefined as PresenceEvent | undefined,
    },
}

export type Topic = keyof typeof topics
export type TopicParams<T extends Topic> = Parameters<(typeof topics)[T]['channel']>[0]
export type TopicEvent<T extends Topic> = NonNullable<(typeof topics)[T]['payload']>
