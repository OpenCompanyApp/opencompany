import { computed, toValue, type MaybeRefOrGetter } from 'vue'
import { useQuery } from '@tanstack/vue-query'
import { requireData } from '@/api/client'
import type { components } from '@/api/schema'
import { workspaceKey } from '@/session/queries'
import { useRuntime } from '@/session/runtime'

export type Routine = components['schemas']['Routine']
export type RoutineRun = components['schemas']['RoutineRun']

type Scope = MaybeRefOrGetter<string | undefined>

export const routinesKey = (workspace: string) => [...workspaceKey(workspace), 'routines'] as const
const routineKey = (workspace: string, routine: string) => [...routinesKey(workspace), routine] as const

/**
 * The overview's search, status totals and select-all operate on the full
 * inventory. Follow the cursor in one cancellable query before showing them.
 */
export async function collectPages<T>(
    load: (cursor: string | undefined) => Promise<{ data: T[]; meta: { next_cursor: string | null } }>,
): Promise<T[]> {
    const rows: T[] = []
    let cursor: string | undefined
    do {
        const page = await load(cursor)
        rows.push(...page.data)
        cursor = page.meta.next_cursor ?? undefined
    } while (cursor)
    return rows
}

export function useRoutines(workspace: Scope) {
    const { api } = useRuntime()
    return useQuery({
        queryKey: computed(() => routinesKey(toValue(workspace) ?? '')),
        enabled: computed(() => !!toValue(workspace)),
        queryFn: ({ queryKey: [, workspace], signal }) => collectPages(async cursor => requireData(
            await api.GET('/workspaces/{workspace}/routines', {
                params: { path: { workspace }, query: { cursor } }, signal,
            }),
        )),
    })
}

export function useRoutine(workspace: Scope, routine: Scope) {
    const { api } = useRuntime()
    return useQuery({
        queryKey: computed(() => routineKey(toValue(workspace) ?? '', toValue(routine) ?? '')),
        enabled: computed(() => !!toValue(workspace) && !!toValue(routine)),
        queryFn: async ({ queryKey: [, workspace, , routine], signal }) => requireData(
            await api.GET('/workspaces/{workspace}/routines/{routine}', {
                params: { path: { workspace, routine } }, signal,
            }),
        ),
    })
}

export function useRoutineAgents(workspace: Scope) {
    const { api } = useRuntime()
    return useQuery({
        queryKey: computed(() => [...workspaceKey(toValue(workspace) ?? ''), 'agents', 'routine-assignees'] as const),
        enabled: computed(() => !!toValue(workspace)),
        queryFn: ({ queryKey: [, workspace], signal }) => collectPages(async cursor => requireData(
            await api.GET('/workspaces/{workspace}/agents', {
                params: { path: { workspace }, query: { cursor } }, signal,
            }),
        )),
    })
}

export function useRoutineRuns(workspace: Scope, routine: Scope) {
    const { api } = useRuntime()
    return useQuery({
        queryKey: computed(() => [...routineKey(toValue(workspace) ?? '', toValue(routine) ?? ''), 'runs'] as const),
        enabled: computed(() => !!toValue(workspace) && !!toValue(routine)),
        queryFn: async ({ queryKey: [, workspace, , routine], signal }) => requireData(
            await api.GET('/workspaces/{workspace}/routines/{routine}/runs', {
                params: { path: { workspace, routine }, query: { limit: 5 } }, signal,
            }),
        ),
        // Dispatch returns before the queue creates a task. Keep the recent
        // history fresh while this editor is visible.
        refetchInterval: 5000,
    })
}

export function useScriptRevisions(workspace: Scope, routine: Scope, cursor: Scope) {
    const { api } = useRuntime()
    return useQuery({
        queryKey: computed(() => [
            ...routineKey(toValue(workspace) ?? '', toValue(routine) ?? ''), 'revisions', toValue(cursor),
        ] as const),
        enabled: computed(() => !!toValue(workspace) && !!toValue(routine)),
        queryFn: async ({ queryKey: [, workspace, , routine, , cursor], signal }) => requireData(
            await api.GET('/workspaces/{workspace}/routines/{routine}/script-revisions', {
                params: { path: { workspace, routine }, query: { cursor, limit: 20 } }, signal,
            }),
        ),
    })
}

export function useScriptRevision(workspace: Scope, routine: Scope, revision: Scope) {
    const { api } = useRuntime()
    return useQuery({
        queryKey: computed(() => [
            ...routineKey(toValue(workspace) ?? '', toValue(routine) ?? ''), 'revision', toValue(revision) ?? '',
        ] as const),
        enabled: computed(() => !!toValue(workspace) && !!toValue(routine) && !!toValue(revision)),
        queryFn: async ({ queryKey: [, workspace, , routine, , revision], signal }) => requireData(
            await api.GET('/workspaces/{workspace}/routines/{routine}/script-revisions/{revision}', {
                params: { path: { workspace, routine, revision } }, signal,
            }),
        ),
        staleTime: Infinity,
    })
}

export function useSchedulePreview(workspace: Scope, expression: Scope, timeZone: Scope) {
    const { api } = useRuntime()
    return useQuery({
        queryKey: computed(() => [
            ...workspaceKey(toValue(workspace) ?? ''), 'routine-schedule', toValue(expression) ?? '', toValue(timeZone),
        ] as const),
        enabled: computed(() => !!toValue(workspace) && !!toValue(expression)),
        retry: false,
        queryFn: async ({ queryKey: [, workspace, , cron_expression, timezone], signal }) => requireData(
            await api.GET('/workspaces/{workspace}/routine-schedule-preview', {
                params: { path: { workspace }, query: { cron_expression, timezone } }, signal,
            }),
        ),
    })
}

export function useToolCatalog(workspace: Scope) {
    const { api } = useRuntime()
    return useQuery({
        queryKey: computed(() => [...workspaceKey(toValue(workspace) ?? ''), 'tool-catalog'] as const),
        enabled: computed(() => !!toValue(workspace)),
        queryFn: async ({ queryKey: [, workspace], signal }) => requireData(
            await api.GET('/workspaces/{workspace}/developer/tool-catalog', {
                params: { path: { workspace } }, signal,
            }),
        ),
    })
}
