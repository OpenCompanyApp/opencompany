import type { NavItem } from '@/shell/nav'
import type { RouteRecordRaw } from 'vue-router'

export const nav: NavItem[] = [
  { id: 'files', label: 'Files', icon: 'ph:folder', iconActive: 'ph:folder-fill', section: 'office', route: 'files' },
  { id: 'calendar', label: 'Calendar', icon: 'ph:calendar', iconActive: 'ph:calendar-fill', section: 'office', route: 'calendar' },
]

export const routes: RouteRecordRaw[] = [
  { path: 'files', name: 'files', meta: { title: 'Files' }, component: () => import('./Files.vue') },
  { path: 'calendar', name: 'calendar', meta: { title: 'Calendar' }, component: () => import('./Calendar.vue') },
]
