import type { AreaModule } from '@/shell/nav'

export const nav: AreaModule['nav'] = [{
    id: 'routines', label: 'Routines', icon: 'ph:lightning', iconActive: 'ph:lightning-fill',
    section: 'agent-work', route: 'routines',
}]

export const routes: AreaModule['routes'] = [
    { path: 'routines', name: 'routines', meta: { title: 'Routines' }, component: () => import('./pages/Routines.vue') },
    { path: 'routines/create', name: 'routine-create', meta: { title: 'Create routine', navId: 'routines' }, component: () => import('./pages/CreateRoutine.vue') },
    { path: 'routines/:routineId/edit', name: 'routine-edit', meta: { title: 'Edit routine', navId: 'routines' },
        component: () => import('./pages/EditRoutine.vue') },
    { path: 'developer/tools', name: 'developer-tools', meta: { title: 'Developer Tools' },
        component: () => import('./pages/Tools.vue') },
    { path: 'developer/code-console', name: 'developer-code-console', meta: { title: 'Code Console' },
        component: () => import('./pages/CodeConsole.vue') },
]
