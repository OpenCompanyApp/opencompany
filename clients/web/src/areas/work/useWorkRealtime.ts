import { watch, type Ref } from 'vue'
import type { createRealtime } from '@/realtime/adapter'
import { useRuntime } from '@/session/runtime'
import { trashKey } from '@/areas/trash/queries'
import { workKeys } from './queries'

/** One shell subscription covers the lists and any mounted detail in this workspace. */
export function useWorkRealtime(workspace: Ref<string | undefined>, realtime: Ref<ReturnType<typeof createRealtime> | undefined>) {
  const { queries } = useRuntime()

  watch([workspace, realtime], ([id, connection], _, cleanup) => {
    if (!id || !connection) return
    const invalidate = (...keys: Array<keyof typeof workKeys>) => {
      for (const key of keys) void queries.invalidateQueries({ queryKey: workKeys[key](id) })
    }

    cleanup(connection.subscribe('workspace.task.updated', { workspaceId: id }, () => {
      // Parent cancellation can update descendant tasks as part of one change.
      invalidate('tasks', 'activity', 'usage', 'status')
    }))
    cleanup(connection.subscribe('workspace.approval.updated', { workspaceId: id }, () => {
      invalidate('approvals', 'activity', 'status')
      void queries.invalidateQueries({ queryKey: trashKey(id) })
    }))
    cleanup(connection.onReconnect(() => {
      invalidate('tasks', 'approvals', 'activity', 'usage', 'status', 'actors')
      void queries.invalidateQueries({ queryKey: trashKey(id) })
    }))
  }, { immediate: true })
}
