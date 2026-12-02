import type { LocationQueryRaw, RouteLocationRaw, RouteRecordRaw, Router } from 'vue-router'

type Section = 'agent-work' | 'office' | 'admin' | 'other'

export interface NavItem {
    route: string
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

// Keep the familiar order for the ported areas. New entries follow them in
// module order, within the section each area declares.
const railOrder = [
    'tasks', 'approvals', 'org', 'routines', 'chat', 'docs', 'files',
    'tables', 'calendar', 'lists', 'activity', 'integrations', 'settings',
]

export function collectAreas(modules: AreaModule[]) {
    const items = new Map<string, NavItem>()
    const routes: RouteRecordRaw[] = []
    for (const area of modules) {
        routes.push(...area.routes)
        for (const item of area.nav) {
            if (items.has(item.id)) throw new Error(`Duplicate navigation item: ${item.id}`)
            items.set(item.id, item)
        }
    }

    const order = new Map(railOrder.map((id, index) => [id, index]))
    const indexOf = (item: NavItem) => order.get(item.id) ?? railOrder.length
    return { nav: [...items.values()].sort((a, b) => indexOf(a) - indexOf(b)), routes }
}

export const { nav, routes: areaRoutes } = collectAreas(
    Object.values(import.meta.glob<AreaModule>('../areas/*/index.ts', { eager: true })),
)

export function navTarget(item: NavItem, slug: string, query?: Record<string, string>): RouteLocationRaw {
    return { name: item.route, params: { ws: slug }, query: query as LocationQueryRaw | undefined }
}

/** Keyboard and palette navigation obey the same registry as rail links. */
export function navigateToArea(router: Router, id: string, slug: string, query?: Record<string, string>) {
    const item = nav.find(entry => entry.id === id)
    if (item) void router.push(navTarget(item, slug, query))
}
