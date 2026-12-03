import { usePendingTrash } from '@/areas/trash/usePendingTrash'
import { useMutation } from '@tanstack/vue-query'
import { intentHeaders, requireData } from '@/api/client'
import type { components } from '@/api/schema'
import { useRuntime } from '@/session/runtime'
import { routinesKey } from './queries'

type Workspace = { workspace: string }
type Target = Workspace & { routine: string }
type Selection = Workspace & { ids: string[] }

export type CreateRoutineInput = components['schemas']['CreateRoutineInput']
export type UpdateRoutineInput = components['schemas']['UpdateRoutineInput']
type CodeExecutionInput = components['schemas']['ConsoleExecutionInput']

/** Mutation variables carry the initiating workspace even if navigation changes before completion. */
export function useRoutineMutations() {
    const { api, queries } = useRuntime()
    const showPendingTrash = usePendingTrash()
    const invalidate = (_result: unknown, { workspace }: Workspace) =>
        queries.invalidateQueries({ queryKey: routinesKey(workspace) })

    const create = useMutation({
        mutationFn: async ({ workspace, body }: Workspace & { body: CreateRoutineInput }) =>
            requireData(await api.POST('/workspaces/{workspace}/routines', { params: { path: { workspace }, header: intentHeaders() }, body })),
        onSuccess: invalidate,
    })
    const update = useMutation({
        mutationFn: async ({ workspace, routine, body }: Target & { body: UpdateRoutineInput }) =>
            requireData(await api.PATCH('/workspaces/{workspace}/routines/{routine}', {
                params: { path: { workspace, routine } }, body,
            })),
        onSuccess: invalidate,
    })
    const remove = useMutation({
        mutationFn: (target: Target) => api.DELETE('/workspaces/{workspace}/routines/{routine}', {
            params: { path: target, header: intentHeaders() },
        }),
        onSuccess: ({ data }, target) => {
            if (data) showPendingTrash(data, target.workspace)
            else return invalidate(undefined, target)
        },
    })
    const run = useMutation({
        mutationFn: async (target: Target) => {
            await api.POST('/workspaces/{workspace}/routines/{routine}/run', { params: { path: target, header: intentHeaders() } })
        },
        onSuccess: invalidate,
    })
    const bulkDelete = useMutation({
        mutationFn: async ({ workspace, ids }: Selection) => {
            let deleted = 0
            for (const routine_ids of routineBatches(ids)) {
                const result = requireData(await api.POST('/workspaces/{workspace}/routines/bulk-trash', {
                    params: { path: { workspace } }, body: { routine_ids },
                }))
                deleted += result.deleted
            }
            return { deleted }
        },
        onSettled: (result, _error, options) => invalidate(result, options),
    })
    const bulkRun = useMutation({
        mutationFn: async ({ workspace, ids }: Selection) => {
            let triggered = 0
            let skipped = 0
            for (const routine_ids of routineBatches(ids)) {
                const result = requireData(await api.POST('/workspaces/{workspace}/routines/bulk-run', {
                    params: { path: { workspace }, header: intentHeaders() }, body: { routine_ids },
                }))
                triggered += result.triggered
                skipped += result.skipped
            }
            return { triggered, skipped }
        },
        onSettled: (result, _error, options) => invalidate(result, options),
    })

    return { create, update, remove, run, bulkDelete, bulkRun }
}

/** Each request has a bounded selection, while the list can select every matching item. */
function* routineBatches(ids: string[]) {
    for (let start = 0; start < ids.length; start += 100) {
        yield ids.slice(start, start + 100)
    }
}

export function useCodeExecution() {
    const { api } = useRuntime()
    return useMutation({
        mutationFn: async ({ workspace, body }: Workspace & { body: CodeExecutionInput }) => requireData(
            await api.POST('/workspaces/{workspace}/developer/execute-code', {
                params: { path: { workspace } }, body,
            }),
        ),
    })
}
