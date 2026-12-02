import { collectPages } from '@/api/pagination'
import { computed, toValue, type MaybeRefOrGetter } from 'vue'
import { queryOptions, useQuery } from '@tanstack/vue-query'
import { requireData, type createApiClient } from '@/api/client'
import type { components } from '@/api/schema'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { workspaceKey } from '@/session/queries'

export type Agent = components['schemas']['Agent']
export type Person = components['schemas']['Person']
export type AgentOverview = components['schemas']['AgentOverview']
export type IdentityFile = components['schemas']['AgentIdentityFile']
export type AgentModel = components['schemas']['AgentModelOption']

export const agentKey = (workspace: string) => [...workspaceKey(workspace), 'agents'] as const
// The rail, org and routine picker observe one fully materialized directory.
export const agentDirectoryKey = (workspace: string) => [...agentKey(workspace), 'directory'] as const
export const personKey = (workspace: string) => [...workspaceKey(workspace), 'people'] as const
export const agentDetailKey = (workspace: string, agent: string) => [...agentKey(workspace), 'detail', agent] as const
export const identityKey = (workspace: string, agent: string) => [...agentDetailKey(workspace, agent), 'identity-files'] as const

export function useAgentDirectory(id: MaybeRefOrGetter<string | undefined>, enabled: MaybeRefOrGetter<boolean> = true) {
  const { api } = useRuntime()
  return useQuery({
    queryKey: computed(() => agentDirectoryKey(toValue(id) ?? '')),
    enabled: computed(() => !!toValue(id) && toValue(enabled)),
    queryFn: ({ queryKey: [, workspace], signal }) => collectPages(signal, async cursor =>
      requireData(await api.GET('/workspaces/{workspace}/agents', {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      }))),
  })
}

export function useDirectory(enabled: MaybeRefOrGetter<boolean> = true) {
  const { id } = useCurrentWorkspace()
  const { api } = useRuntime()
  const active = computed(() => !!id.value && toValue(enabled))
  const agents = useAgentDirectory(id, active)
  const people = useQuery({
    queryKey: computed(() => [...personKey(id.value ?? ''), 'directory'] as const),
    enabled: active,
    queryFn: ({ queryKey: [, workspace], signal }) => collectPages(signal, async cursor =>
      requireData(await api.GET('/workspaces/{workspace}/people', {
        params: { path: { workspace }, query: { cursor, limit: 100 } }, signal,
      }))),
  })
  const participants = computed(() => [
    ...(people.data.value ?? []).map(person => ({ ...person, type: 'human' as const })),
    ...(agents.data.value ?? []).map(agent => ({ ...agent, type: 'agent' as const })),
  ].sort((a, b) => a.name.localeCompare(b.name)))

  return { agents, people, participants }
}

export function useAgentRecord(agent: MaybeRefOrGetter<string>, active: MaybeRefOrGetter<boolean> = true) {
  const { id } = useCurrentWorkspace()
  const { api } = useRuntime()
  return useQuery({
    queryKey: computed(() => agentDetailKey(id.value ?? '', toValue(agent))),
    enabled: computed(() => !!id.value && !!toValue(agent) && toValue(active)),
    queryFn: async ({ queryKey: [, workspace, , , agent], signal }) =>
      requireData(await api.GET('/workspaces/{workspace}/agents/{agent}', { params: { path: { workspace, agent } }, signal })),
  })
}

export function useAgentDetail(agent: MaybeRefOrGetter<string>) {
  const { id } = useCurrentWorkspace()
  const { api } = useRuntime()
  const record = useAgentRecord(agent)
  const key = computed(() => agentDetailKey(id.value ?? '', toValue(agent)))
  const enabled = computed(() => !!id.value && !!toValue(agent))
  const overview = useQuery({
    queryKey: computed(() => [...key.value, 'overview'] as const), enabled,
    queryFn: async ({ queryKey: [, workspace, , , agent], signal }) =>
      requireData(await api.GET('/workspaces/{workspace}/agents/{agent}/overview', { params: { path: { workspace, agent } }, signal })),
  })
  return { record, overview }
}

export function useIdentityFiles(agent: MaybeRefOrGetter<string>, enabled: MaybeRefOrGetter<boolean>) {
  const { id } = useCurrentWorkspace()
  const { api } = useRuntime()
  return useQuery({
    queryKey: computed(() => identityKey(id.value ?? '', toValue(agent))),
    enabled: computed(() => !!id.value && !!toValue(agent) && toValue(enabled)),
    queryFn: async ({ queryKey: [, workspace, , , agent], signal }) =>
      requireData(await api.GET('/workspaces/{workspace}/agents/{agent}/identity-files', { params: { path: { workspace, agent } }, signal })).files,
  })
}

export function usePerson(person: MaybeRefOrGetter<string>) {
  const { id } = useCurrentWorkspace()
  const { api } = useRuntime()
  return useQuery({
    queryKey: computed(() => [...personKey(id.value ?? ''), 'detail', toValue(person)] as const),
    enabled: computed(() => !!id.value && !!toValue(person)),
    queryFn: async ({ queryKey: [, workspace, , , person], signal }) =>
      requireData(await api.GET('/workspaces/{workspace}/people/{person}', { params: { path: { workspace, person } }, signal })),
  })
}

export const agentModelsQuery = (api: ReturnType<typeof createApiClient>, workspace: string) => queryOptions({
  queryKey: [...workspaceKey(workspace), 'agent-models'] as const,
  queryFn: async ({ signal }) =>
    requireData(await api.GET('/workspaces/{workspace}/agent-models', { params: { path: { workspace } }, signal })).models,
})

export function useAgentModels(enabled: MaybeRefOrGetter<boolean> = true) {
  const { id } = useCurrentWorkspace()
  const { api } = useRuntime()
  return useQuery(computed(() => ({
    ...agentModelsQuery(api, id.value ?? ''),
    enabled: !!id.value && toValue(enabled),
  })))
}
