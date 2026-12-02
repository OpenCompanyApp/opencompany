import { useRoute } from 'vue-router'
import { legacyHref } from '@/shell/nav'
import type { User } from '@/types'

/** Profile and agent pages can be reached through their existing workspace links during cutover. */
export function useMemberHref() {
  const route = useRoute()
  return (member: User) => legacyHref(
    String(route.params.ws),
    `${member.type === 'agent' ? 'agent' : 'profile'}/${encodeURIComponent(member.id)}`,
  )
}
