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
    /** Legacy Reverb payload key, documented in the realtime appendix. */
    currentTask: string | null
}

interface TaskEvent {
    action: string
    task: { id: string; status: string; title: string; parent_task_id: string | null }
}

interface ApprovalEvent {
    action: 'created' | 'resolved'
    approval: { id: string; workspace_id: string; status: 'pending' | 'approved' | 'rejected' }
}

function privateTopic<Params, Event>(channel: (params: Params) => string, event: string) {
    return { kind: 'private' as const, channel, event, payload: undefined as Event | undefined }
}

export const topics = {
    'workspace.agent.updated': privateTopic<{ workspaceId: string }, { id: string }>(
        ({ workspaceId }) => `workspace.${workspaceId}.agents`, '.agent.updated',
    ),
    'workspace.agent.status': privateTopic<{ workspaceId: string }, AgentStatusEvent>(
        ({ workspaceId }) => `workspace.${workspaceId}.agents`, '.AgentStatusUpdated',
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
