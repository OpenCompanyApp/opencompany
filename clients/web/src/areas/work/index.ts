import type { NavItem } from '@/shell/nav'
import type { RouteRecordRaw } from 'vue-router'

export const nav: NavItem[] = [
  { id: 'tasks', label: 'Tasks', icon: 'ph:check-square', iconActive: 'ph:check-square-fill', section: 'agent-work', shortcut: 'G T', route: 'tasks' },
  { id: 'approvals', label: 'Approvals', icon: 'ph:seal-check', iconActive: 'ph:seal-check-fill', section: 'agent-work', shortcut: 'G A', route: 'approvals' },
  { id: 'activity', label: 'Activity', icon: 'ph:pulse', iconActive: 'ph:pulse-fill', section: 'other', route: 'activity' },
]

export const routes: RouteRecordRaw[] = [
  { path: 'tasks', name: 'tasks', meta: { title: 'Tasks' }, component: () => import('./Tasks.vue') },
  { path: 'tasks/analytics', name: 'task-analytics', meta: { title: 'Token Analytics', navId: 'tasks' }, component: () => import('./Analytics.vue') },
  { path: 'tasks/:id', name: 'task', meta: { title: 'Task', navId: 'tasks' }, component: () => import('./TaskDetail.vue') },
  { path: 'approvals', name: 'approvals', meta: { title: 'Approvals' }, component: () => import('./Approvals.vue') },
  { path: 'approvals/:id', name: 'approval', meta: { title: 'Approval', navId: 'approvals' }, component: () => import('./ApprovalDetail.vue') },
  { path: 'activity', name: 'activity', meta: { title: 'Activity' }, component: () => import('./Activity.vue') },
]
