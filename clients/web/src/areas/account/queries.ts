import { computed, onScopeDispose, ref, toValue, watch, type MaybeRefOrGetter } from 'vue'
import { useQueries } from '@tanstack/vue-query'
import type { components, operations } from '@/api/schema'
import { requireData } from '@/api/client'
import { workspaceKey } from '@/session/queries'
import { useRuntime } from '@/session/runtime'

export type SearchResult = components['schemas']['WorkspaceSearchResult']
type ResourceType = operations['searchWorkspace']['parameters']['query']['type']
type SearchMode = 'commands' | 'files' | 'channels' | 'agents'

const resourceTypes: ResourceType[] = ['channels', 'users', 'documents', 'messages', 'tasks']

export function paletteSearch(term: string, mode: SearchMode): { term: string; types: ResourceType[]; agentsOnly: boolean } {
  const clean = term.trim()
  const agentsOnly = clean.startsWith('@') || (!clean.startsWith('#') && mode === 'agents')
  const channelsOnly = clean.startsWith('#') || mode === 'channels'
  const types = agentsOnly ? ['users'] as const
    : channelsOnly ? ['channels'] as const
    : mode === 'files' ? ['documents'] as const : resourceTypes

  return {
    term: clean.replace(/^[@#]/, '').trim(),
    types: [...types],
    agentsOnly,
  }
}

/** Remote results stay separate by term, workspace and type. Closing the palette disables all queries. */
export function useWorkspaceSearch(
  workspace: MaybeRefOrGetter<string | undefined>,
  search: MaybeRefOrGetter<string>,
  mode: MaybeRefOrGetter<SearchMode>,
  open: MaybeRefOrGetter<boolean>,
) {
  const { api } = useRuntime()
  const input = computed(() => paletteSearch(toValue(search), toValue(mode)))
  const debouncedTerm = ref('')
  let timer: ReturnType<typeof setTimeout> | undefined
  watch([() => input.value.term, () => toValue(open)], ([term, visible]) => {
    clearTimeout(timer)
    debouncedTerm.value = ''
    if (visible && term) timer = setTimeout(() => { debouncedTerm.value = term }, 200)
  }, { immediate: true })
  onScopeDispose(() => clearTimeout(timer))

  const results = useQueries({
    queries: computed(() => {
      const id = toValue(workspace)
      const q = debouncedTerm.value
      if (!id || !q || input.value.term !== q || !toValue(open)) return []

      const user_type = input.value.agentsOnly ? 'agent' : undefined
      return input.value.types.map(type => ({
        queryKey: [...workspaceKey(id), 'search', type, q, user_type] as const,
        queryFn: async ({ signal }: { signal: AbortSignal }) => requireData(await api.GET('/workspaces/{workspace}/search', {
          params: { path: { workspace: id }, query: { q, type, user_type, limit: 10 } },
          signal,
        })),
        staleTime: 15_000,
        retry: false,
      }))
    }),
  })

  return {
    rows: computed(() => results.value.flatMap(result => result.data?.data ?? [])),
    searching: computed(() => Boolean(toValue(open) && input.value.term && debouncedTerm.value !== input.value.term)
      || results.value.some(result => result.isPending)),
    searchFailed: computed(() => results.value.some(result => result.isError)),
  }
}
