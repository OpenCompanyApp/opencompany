// Presentation props of the shared wrappers, kept stable during the port.
// API resources are generated separately in api/schema.d.ts.
export type AgentStatus = string
export type PresenceStatus = 'online' | 'away' | 'busy' | 'offline'
export type EntityType = string
export type AgentType = 'manager' | 'writer' | 'analyst' | 'creative' | 'researcher' | 'coder' | 'coordinator' | 'system'

export interface UserExternalIdentity {
  id: string
  userId: string
  provider: string
  externalId: string
  displayName?: string
}

export interface User {
  id: string
  name: string
  avatar?: string
  email?: string
  type?: EntityType
  agentType?: AgentType | string
  status?: AgentStatus | string
  presence?: PresenceStatus
  lastSeenAt?: Date
  currentTask?: string
  isAgent?: boolean
  isAI?: boolean
  awaitingApprovalId?: string
  mustWaitForApproval?: boolean
  brain?: string
  role?: 'admin' | 'editor' | 'viewer' | 'owner'
  externalIdentities?: UserExternalIdentity[]
}

