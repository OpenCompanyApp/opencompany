import { useRoute, useRouter } from 'vue-router'
import type { User } from '@/types'

/** Link workspace members to the corresponding agent or person detail route. */
export function useMemberHref() {
  const route = useRoute()
  const router = useRouter()
  return (member: User) => router.resolve({
    name: member.type === 'agent' ? 'agent' : 'person',
    params: { ws: route.params.ws, id: member.id },
  }).href
}
