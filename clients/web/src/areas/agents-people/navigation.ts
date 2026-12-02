import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useRouter } from 'vue-router'

/** Build named SPA routes with the current workspace slug. */
export function useAreaLinks() {
  const router = useRouter()
  const { workspace } = useCurrentWorkspace()
  const slug = () => workspace.value?.slug ?? ''
  const agentUrl = (id: string) => ({ name: 'agent', params: { ws: slug(), id } })
  const memberUrl = (person: { id: string; type?: string }) => ({
    name: person.type === 'agent' ? 'agent' : 'person', params: { ws: slug(), id: person.id },
  })
  const areaUrl = (name: string, query: Record<string, string> = {}) => (
    router.resolve({ name, params: { ws: slug() }, query }).href
  )

  return {
    agentUrl, memberUrl,
    messageUrl: (id: string) => areaUrl('chat', { dm: id }),
    integrationsUrl: () => areaUrl('integrations'),
    taskUrl: (id: string) => router.resolve({ name: 'task', params: { ws: slug(), id } }).href,
  }
}
