import type { RouteRecordRaw } from 'vue-router'
import type { NavItem } from '@/shell/nav'

export const nav: NavItem[] = [
  { id: 'tables', label: 'Tables', icon: 'ph:table', iconActive: 'ph:table-fill', section: 'office', route: 'tables' },
  { id: 'lists', label: 'Lists', icon: 'ph:kanban', iconActive: 'ph:kanban-fill', section: 'office', route: 'lists' },
]

export const routes: RouteRecordRaw[] = [
  {
    path: 'tables',
    name: 'tables',
    component: () => import('./tables/TablesLayout.vue'),
    children: [
      { path: ':tableId', name: 'table', props: true, component: () => import('./tables/TablePage.vue') },
    ],
  },
  { path: 'lists', name: 'lists', component: () => import('./lists/ListsPage.vue') },
]
