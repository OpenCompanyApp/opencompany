import { useRoute, useRouter } from 'vue-router'
import { legacyHref } from '@/shell/nav'

/** Links remain navigable while the Work area still serves task detail. */
function useWorkLink(area: 'tasks' | 'approvals') {
  const route = useRoute()
  const router = useRouter()
  return (task: string) => {
    const ws = String(route.params.ws)
    const detail = `${area}/${encodeURIComponent(task)}`
    const resolved = router.resolve({ path: `/w/${encodeURIComponent(ws)}/${detail}` })
    return resolved.name !== 'not-found' ? resolved.href : legacyHref(ws, detail)
  }
}

export const useTaskLink = () => useWorkLink('tasks')
export const useApprovalLink = () => useWorkLink('approvals')
