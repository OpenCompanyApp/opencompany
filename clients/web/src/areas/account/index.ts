import type { NavItem } from '@/shell/nav'
import type { RouteRecordRaw } from 'vue-router'

// The account page is reached from the existing User menu.
export const nav: NavItem[] = []
export const routes: RouteRecordRaw[] = [
  { path: 'profile', name: 'account', meta: { title: 'Profile' }, component: () => import('./Profile.vue') },
]
