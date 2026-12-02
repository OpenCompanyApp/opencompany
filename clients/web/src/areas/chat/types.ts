import type { components } from '@/api/schema'
import type { User } from '@/types'

export type { AgentStatus, User } from '@/types'

type Schemas = components['schemas']

export type Participant = Schemas['ChatParticipant']
export type Channel = Omit<Schemas['ChatChannel'], 'members'> & { members: User[] }
export type TaskStep = Schemas['ChatResponseStep']
export type AgentTask = Omit<Schemas['ChatResponseTask'], 'agent'> & { agent: User | null }
export type WorkspaceStatus = Schemas['ChatStatus']

export type ChannelType = 'private' | 'public'
export type Message = Omit<Schemas['ChatMessage'], 'author'> & {
  author: User | null
  streaming?: boolean
}

export function asUser(participant: Participant): User {
  return {
    id: participant.id,
    name: participant.name,
    type: participant.type,
    avatar: participant.avatar_url ?? undefined,
    status: participant.status ?? undefined,
    agentType: participant.agent_type ?? undefined,
  }
}

export function asChannel(channel: Schemas['ChatChannel']): Channel {
  return { ...channel, members: channel.members.map(asUser) }
}

export function asMessage(message: Schemas['ChatMessage']): Message {
  return { ...message, author: message.author && asUser(message.author) }
}

export type ApprovalRequest = Omit<Schemas['ChatApprovalCard'], 'requester'> & { requester: User | null }
