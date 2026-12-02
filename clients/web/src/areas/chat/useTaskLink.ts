import { useRoute, useRouter } from 'vue-router'

/** Resolve Work details with the SPA's configured history base. */
function useWorkLink(name: 'task' | 'approval') {
  const route = useRoute()
  const router = useRouter()
  return (id: string) => router.resolve({ name, params: { ws: String(route.params.ws), id } }).href
}

export const useTaskLink = () => useWorkLink('task')
export const useApprovalLink = () => useWorkLink('approval')
