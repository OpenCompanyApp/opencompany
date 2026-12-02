import type { NavItem } from '@/shell/nav'
import type { RouteRecordRaw } from 'vue-router'

export const nav: NavItem[] = [
  { id: 'settings', label: 'Settings', icon: 'ph:gear', iconActive: 'ph:gear-fill', section: 'admin', shortcut: 'G S', adminOnly: true, route: 'settings' },
]

export const routes: RouteRecordRaw[] = [
  { path: 'settings', name: 'settings', meta: { title: 'Settings' }, component: () => import('./WorkspaceAdmin.vue') },
]
