import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { legacyHref, nav, navTarget } from '@/shell/nav'
import { useRouter } from 'vue-router'

/** Area links use named SPA routes. Cross-area links follow the migration registry. */
export function useAreaLinks() {
  const router = useRouter()
  const { workspace } = useCurrentWorkspace()
  const slug = () => workspace.value?.slug ?? ''
  const agentUrl = (id: string) => ({ name: 'agent', params: { ws: slug(), id } })
  const memberUrl = (person: { id: string; type?: string }) => ({
    name: person.type === 'agent' ? 'agent' : 'person', params: { ws: slug(), id: person.id },
  })
  const areaUrl = (area: string, query: Record<string, string> = {}) => {
    const item = nav.find(entry => entry.id === area)
    return item?.route ? router.resolve(navTarget(item, slug(), query)).href : legacyHref(slug(), area, query)
  }

  return {
    agentUrl, memberUrl,
    messageUrl: (id: string) => areaUrl('chat', { dm: id }),
    integrationsUrl: () => areaUrl('integrations'),
    taskUrl: (id: string) => router.hasRoute('task')
      ? router.resolve({ name: 'task', params: { ws: slug(), id } }).href
      : legacyHref(slug(), 'tasks/' + encodeURIComponent(id)),
  }
}
