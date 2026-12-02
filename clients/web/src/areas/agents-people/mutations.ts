import { useMutation } from '@tanstack/vue-query'
import type { components, paths } from '@/api/schema'
import { requireData } from '@/api/client'
import { useRuntime } from '@/session/runtime'
import { agentDetailKey, agentDirectoryKey, agentKey } from './queries'

type Target = { workspace: string; agent: string }
type Schema = components['schemas']
type Scope = paths['/workspaces/{workspace}/agents/{agent}/grants/{scope}']['parameters']['path']['scope']

/** Bind each mutation to the workspace at submission, including the cache refresh. */
export function useAgentMutations() {
  const { api, queries } = useRuntime()
  const refresh = (_: unknown, { workspace }: { workspace: string }) =>
    queries.invalidateQueries({ queryKey: agentKey(workspace) })

  const create = useMutation({
    mutationFn: async ({ workspace, body, replayKey }: { workspace: string; body: Schema['AgentCreate']; replayKey: string }) =>
      requireData(await api.POST('/workspaces/{workspace}/agents', {
        params: { path: { workspace }, header: { 'Idempotency-Key': replayKey } }, body,
      })),
    onSuccess: (agent, { workspace }) => {
      // The newly provisioned detail is already authoritative. Navigation
      // need not wait for the previous page's active snapshots to refetch.
      queries.setQueryData(agentDetailKey(workspace, agent.id), agent)
      void queries.invalidateQueries({ queryKey: agentDirectoryKey(workspace), exact: true })
    },
  })
  const update = useMutation({
    mutationFn: async ({ body, ...path }: Target & { body: Schema['AgentUpdate'] }) =>
      requireData(await api.PATCH('/workspaces/{workspace}/agents/{agent}', { params: { path }, body })),
    onSuccess: refresh,
  })
  const remove = useMutation({
    mutationFn: async (path: Target) => {
      await api.DELETE('/workspaces/{workspace}/agents/{agent}', { params: { path } })
    },
    onSuccess: refresh,
  })
  const identity = useMutation({
    mutationFn: async ({ content, ...path }: Target & { kind: Schema['AgentIdentityFile']['kind']; content: string }) =>
      requireData(await api.PUT('/workspaces/{workspace}/agents/{agent}/identity-files/{kind}', {
        params: { path }, body: { content },
      })),
    onSuccess: refresh,
  })
  const access = useMutation({
    mutationFn: async ({ keys, ...path }: Target & { scope: Scope; keys: string[] }) => {
      await api.PUT('/workspaces/{workspace}/agents/{agent}/grants/{scope}', { params: { path }, body: { keys } })
    },
    onSuccess: refresh,
  })
  const tools = useMutation({
    mutationFn: async ({ grants, ...path }: Target & Schema['AgentToolGrantSet']) => {
      await api.PUT('/workspaces/{workspace}/agents/{agent}/grants/tools', { params: { path }, body: { grants } })
    },
    onSuccess: refresh,
  })
  return { create, update, remove, identity, access, tools }
}
