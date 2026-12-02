import { defineAsyncComponent } from 'vue'
import type { NavItem } from '@/shell/nav'
import type { RouteRecordRaw } from 'vue-router'

export const SpawnAgentModal = defineAsyncComponent(() => import('./SpawnAgentModal.vue'))

export const routes: RouteRecordRaw[] = [
  { path: 'org', name: 'org', component: () => import('./OrgPage.vue') },
  { path: 'agent/:id', name: 'agent', component: () => import('./AgentPage.vue'), props: true },
  { path: 'profile/:id', name: 'person', component: () => import('./PersonPage.vue'), props: true },
]

export const nav: NavItem[] = [
  { id: 'org', label: 'Organization', icon: 'ph:tree-structure', iconActive: 'ph:tree-structure-fill', section: 'agent-work', shortcut: 'G O', route: 'org' },
]
