import type { components } from '@/api/schema'
import type { User } from '@/types'

type Schemas = components['schemas']

export type Task = Schemas['WorkTask']
export type TaskStep = Schemas['WorkTaskStep']
export type AgentRun = Schemas['WorkAgentRun']
export type SkippedChange = Schemas['WorkRunReversion']['conflicts'][number]
export type WorkActor = Schemas['WorkActor']
export type Approval = Schemas['WorkApproval']
export type Activity = Schemas['WorkActivity']
export type CodeTrace = Schemas['WorkCodeTrace']
export type BridgeCall = Schemas['WorkBridgeCall']
export type TokenUsage = Schemas['WorkTokenUsage']

/** The shared avatar takes presentation props, independent of API resources. */
export function avatarUser(actor: WorkActor): User {
  return {
    id: actor.id,
    name: actor.name,
    type: actor.type,
    avatar: actor.avatar_url ?? undefined,
    agentType: actor.agent_type ?? undefined,
    status: actor.status ?? undefined,
  }
}

/** Older tasks can store an empty JSON array where a checkpoint stores metadata. */
export function stepMetadata(step: TaskStep): Schemas['WorkStepMetadata'] | null {
  return step.metadata && !Array.isArray(step.metadata) ? step.metadata : null
}
