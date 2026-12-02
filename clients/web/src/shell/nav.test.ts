import { expect, it } from 'vitest'
import { collectAreas, legacyHref, navTarget, type NavItem } from './nav'

it('replaces a legacy item in place and preserves remaining legacy workspace URLs', () => {
    const chat: NavItem = { id: 'chat', label: 'Chat', section: 'office', icon: 'ph:chat-circle', route: 'chat' }
    const route = { path: 'chat', name: 'chat', component: { template: '<div />' } }
    const { nav, routes } = collectAreas([{ nav: [chat], routes: [route] }])
    expect(routes).toEqual([route])
    expect(nav.filter(item => item.section === 'office').slice(0, 2).map(item => item.id)).toEqual(['chat', 'docs'])
    expect(nav.find(item => item.id === 'chat')).toEqual(chat)
    expect(navTarget(chat, 'my-workspace')).toMatchObject({ name: 'chat', params: { ws: 'my-workspace' } })
    expect(legacyHref('my workspace', 'docs', { action: 'new document' })).toBe('/w/my%20workspace/docs?action=new+document')
    expect(() => collectAreas([{ nav: [chat, chat], routes: [] }])).toThrow('Duplicate navigation item: chat')
})
