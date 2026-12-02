import type { LocationQueryRaw, RouteLocationRaw, RouteRecordRaw, Router } from 'vue-router'

type Section = 'agent-work' | 'office' | 'admin' | 'other'

type NavDestination =
    | { route: string; legacy_href?: never }
    | { legacy_href: string; route?: never }

export type NavItem = NavDestination & {
    id: string
    label: string
    icon: string
    iconActive?: string
    section: Section
    shortcut?: string
    adminOnly?: boolean
}

export interface AreaModule {
    nav: NavItem[]
    routes: RouteRecordRaw[]
}

const legacy = (
    id: string, label: string, icons: [string, string], section: Section, shortcut?: string,
): NavItem => ({
    id, label, icon: icons[0], iconActive: icons[1], section, shortcut,
    legacy_href: id, adminOnly: section === 'admin',
})

const legacyItems: NavItem[] = [
    legacy('tasks', 'Tasks', ['ph:check-square', 'ph:check-square-fill'], 'agent-work', 'G T'),
    legacy('approvals', 'Approvals', ['ph:seal-check', 'ph:seal-check-fill'], 'agent-work', 'G A'),
    legacy('org', 'Organization', ['ph:tree-structure', 'ph:tree-structure-fill'], 'agent-work', 'G O'),
    legacy('routines', 'Routines', ['ph:lightning', 'ph:lightning-fill'], 'agent-work'),
    legacy('chat', 'Chat', ['ph:chat-circle', 'ph:chat-circle-fill'], 'office', 'G C'),
    legacy('docs', 'Docs', ['ph:file-text', 'ph:file-text-fill'], 'office', 'G D'),
    legacy('files', 'Files', ['ph:folder', 'ph:folder-fill'], 'office'),
    legacy('tables', 'Tables', ['ph:table', 'ph:table-fill'], 'office'),
    legacy('calendar', 'Calendar', ['ph:calendar', 'ph:calendar-fill'], 'office'),
    legacy('lists', 'Lists', ['ph:kanban', 'ph:kanban-fill'], 'office'),
    legacy('activity', 'Activity', ['ph:pulse', 'ph:pulse-fill'], 'other'),
    legacy('integrations', 'Integrations', ['ph:plugs-connected', 'ph:plugs-connected-fill'], 'admin'),
    legacy('settings', 'Settings', ['ph:gear', 'ph:gear-fill'], 'admin', 'G S'),
]

/** An area replaces its legacy entry by ID and retains its sidebar position. */
export function collectAreas(modules: AreaModule[]) {
    const items = new Map(legacyItems.map(item => [item.id, item]))
    const registered = new Set<string>()
    const routes: RouteRecordRaw[] = []
    for (const area of modules) {
        routes.push(...area.routes)
        for (const item of area.nav) {
            if (registered.has(item.id)) throw new Error(`Duplicate navigation item: ${item.id}`)
            registered.add(item.id)
            items.set(item.id, item)
        }
    }
    return { nav: [...items.values()], routes }
}

export const { nav, routes: areaRoutes } = collectAreas(
    Object.values(import.meta.glob<AreaModule>('../areas/*/index.ts', { eager: true })),
)

export function legacyHref(slug: string, path: string, query: Record<string, string> = {}) {
    const search = new URLSearchParams(query).toString()
    return `/w/${encodeURIComponent(slug)}/${path}${search ? '?' + search : ''}`
}

export function navTarget(item: NavItem, slug: string, query?: Record<string, string>): RouteLocationRaw {
    return { name: item.route, params: { ws: slug }, query: query as LocationQueryRaw | undefined }
}

/** Keyboard and palette navigation obey the same migration registry as rail links. */
export function navigateToArea(router: Router, id: string, slug: string, query?: Record<string, string>) {
    const item = nav.find(entry => entry.id === id)
    if (!item) return
    if (item.legacy_href !== undefined) window.location.assign(legacyHref(slug, item.legacy_href, query))
    else void router.push(navTarget(item, slug, query))
}
