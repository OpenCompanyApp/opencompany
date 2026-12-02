import type { NavItem } from '@/shell/nav'
import type { RouteRecordRaw } from 'vue-router'

export const nav: NavItem[] = [
  { id: 'integrations', label: 'Integrations', icon: 'ph:plugs-connected', section: 'admin', adminOnly: true, route: 'integrations' },
]

export const routes: RouteRecordRaw[] = [
  { path: 'integrations', name: 'integrations', meta: { title: 'Integrations' }, component: () => import('./IntegrationsRoute.vue') },
]
