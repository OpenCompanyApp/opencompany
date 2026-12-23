import { useMutation } from '@tanstack/vue-query'
import { intentHeaders, requireData } from '@/api/client'
import type { components } from '@/api/schema'
import { workspaceKey } from '@/session/queries'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { trashKey } from '@/areas/trash/queries'
import { workKeys } from './queries'

export function useTaskTransition() {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useMutation({
    mutationFn: ({ task, body }: { task: string; body: components['schemas']['WorkTaskTransition'] }) => {
      const workspace = id.value
      if (!workspace) throw new Error('No workspace selected.')
      return api.POST('/workspaces/{workspace}/tasks/{task}/transition', {
        params: { path: { workspace, task }, header: intentHeaders() }, body,
      }).then(response => ({ workspace, task: requireData(response) }))
    },
    onSuccess: ({ workspace }) => Promise.all([
      queries.invalidateQueries({ queryKey: workKeys.tasks(workspace) }),
      queries.invalidateQueries({ queryKey: workKeys.activity(workspace) }),
    ]),
  })
}

/** An undo can touch any document, table or list, so refresh the whole workspace. */
export function useUndoRun() {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useMutation({
    mutationFn: (run: string) => {
      const workspace = id.value
      if (!workspace) throw new Error('No workspace selected.')
      return api.POST('/workspaces/{workspace}/agent-runs/{run}/revert', {
        params: { path: { workspace, run }, header: intentHeaders() },
      }).then(response => ({ workspace, ...requireData(response) }))
    },
    onSuccess: ({ workspace }) => {
      // Show the result at once. The refreshed views follow.
      void queries.invalidateQueries({ queryKey: workspaceKey(workspace) })
      void queries.invalidateQueries({ queryKey: trashKey(workspace) })
    },
  })
}

export function useApprovalDecision() {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()
  return useMutation({
    mutationFn: ({ approval, decision }: { approval: string; decision: 'approved' | 'rejected' }) => {
      const workspace = id.value
      if (!workspace) throw new Error('No workspace selected.')
      return api.POST('/workspaces/{workspace}/approvals/{approval}/decide', {
        params: { path: { workspace, approval } }, body: { decision },
      }).then(response => ({ workspace, approval: requireData(response) }))
    },
    onSuccess: ({ workspace, approval }) => {
      queries.setQueryData([...workKeys.approvals(workspace), 'detail', approval.id], approval)
      if (approval.trash && approval.status === 'approved') {
        return queries.invalidateQueries({ queryKey: workspaceKey(workspace) })
      }
      return Promise.all([
        queries.invalidateQueries({ queryKey: workKeys.approvals(workspace) }),
        approval.purge && queries.invalidateQueries({ queryKey: trashKey(workspace) }),
        queries.invalidateQueries({ queryKey: workKeys.activity(workspace) }),
      ])
    },
  })
}
