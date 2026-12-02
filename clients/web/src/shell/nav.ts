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
    id: string, label: string, icon: string, section: Section, shortcut?: string,
): NavItem => ({
    id, label, icon: `ph:${icon}`, iconActive: `ph:${icon}-fill`, section, shortcut,
    legacy_href: id, adminOnly: section === 'admin',
})

const legacyItems: NavItem[] = [
    legacy('tasks', 'Tasks', 'check-square', 'agent-work', 'G T'),
    legacy('approvals', 'Approvals', 'seal-check', 'agent-work', 'G A'),
    legacy('org', 'Organization', 'tree-structure', 'agent-work', 'G O'),
    legacy('routines', 'Routines', 'lightning', 'agent-work'),
    legacy('chat', 'Chat', 'chat-circle', 'office', 'G C'),
    legacy('docs', 'Docs', 'file-text', 'office', 'G D'),
    legacy('files', 'Files', 'folder', 'office'),
    legacy('tables', 'Tables', 'table', 'office'),
    legacy('calendar', 'Calendar', 'calendar', 'office'),
    legacy('lists', 'Lists', 'kanban', 'office'),
    legacy('activity', 'Activity', 'pulse', 'other'),
    legacy('integrations', 'Integrations', 'plugs-connected', 'admin'),
    legacy('settings', 'Settings', 'gear', 'admin', 'G S'),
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
