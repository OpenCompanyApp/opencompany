import { expect, it } from 'vitest'
import { collectAreas, navTarget, type NavItem } from './nav'

it('uses area routes and keeps sidebar ordering', () => {
    const chat: NavItem = { id: 'chat', label: 'Chat', section: 'office', icon: 'ph:chat-circle', route: 'chat' }
    const route = { path: 'chat', name: 'chat', component: { template: '<div />' } }
    const docs: NavItem = { ...chat, id: 'docs', route: 'docs', label: 'Docs' }
    const { nav, routes } = collectAreas([{ nav: [docs, chat], routes: [route] }])
    expect(routes).toEqual([route])
    expect(nav.filter(item => item.section === 'office').slice(0, 2).map(item => item.id)).toEqual(['chat', 'docs'])
    expect(nav.find(item => item.id === 'chat')).toEqual(chat)
    expect(navTarget(chat, 'my-workspace')).toMatchObject({ name: 'chat', params: { ws: 'my-workspace' } })
    expect(() => collectAreas([{ nav: [chat, chat], routes: [] }])).toThrow('Duplicate navigation item: chat')
})
