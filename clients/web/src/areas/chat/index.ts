import type { NavItem } from '@/shell/nav'
import type { RouteRecordRaw } from 'vue-router'

export const nav: NavItem[] = [
  { id: 'chat', label: 'Chat', icon: 'ph:chat-circle', iconActive: 'ph:chat-circle-fill', section: 'office', shortcut: 'G C', route: 'chat' },
]

export const routes: RouteRecordRaw[] = [
  { path: 'chat', name: 'chat', component: () => import('./Chat.vue'), meta: { title: 'Chat' } },
]
