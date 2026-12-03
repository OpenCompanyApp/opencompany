import type { components } from '@/api/schema'
import { workKeys } from '@/areas/work/queries'
import { useToast } from '@/composables/useToast'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'

/** Surface a parked DELETE without removing the live item or navigating away. */
export function usePendingTrash() {
  const toast = useToast()
  const { queries } = useRuntime()
  const { workspace } = useCurrentWorkspace()

  return (pending: components['schemas']['WorkPendingTrash'], workspaceId: string) => {
    void queries.invalidateQueries({ queryKey: workKeys.approvals(workspaceId) })
    if (workspace.value?.id !== workspaceId) return
    toast.infoWithLink('Trash pending approval', 'View approval', {
      name: 'approval', params: { ws: workspace.value.slug, id: pending.approval.id },
    })
  }
}
