import type { RouteRecordRaw } from 'vue-router'
import type { NavItem } from '@/shell/nav'

export const routes: RouteRecordRaw[] = [
  { path: 'docs', name: 'docs', component: () => import('./DocsPage.vue') },
]

export const nav: NavItem[] = [
  { id: 'docs', label: 'Docs', icon: 'ph:file-text', iconActive: 'ph:file-text-fill', section: 'office', shortcut: 'G D', route: 'docs' },
]
