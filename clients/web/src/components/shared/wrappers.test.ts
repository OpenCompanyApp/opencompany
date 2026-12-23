import { afterEach, expect, it, vi } from 'vitest'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createMemoryHistory, createRouter } from 'vue-router'
import { ContextMenuItem, DropdownMenuItem, SelectRoot, TooltipRoot } from 'reka-ui'
import AgentAvatar from './AgentAvatar.vue'
import AppToast from './AppToast.vue'
import Badge from './Badge.vue'
import Button from './Button.vue'
import Checkbox from './Checkbox.vue'
import ConfirmDialog from './ConfirmDialog.vue'
import ContextMenu from './ContextMenu.vue'
import DropdownMenu from './DropdownMenu.vue'
import Icon from './Icon.vue'
import Input from './Input.vue'
import Modal from './Modal.vue'
import Popover from './Popover.vue'
import PresenceRow from './PresenceRow.vue'
import SearchInput from './SearchInput.vue'
import Select from './Select.vue'
import Skeleton from './Skeleton.vue'
import Slideover from './Slideover.vue'
import Tooltip from './Tooltip.vue'
import WorkspaceIcon from './WorkspaceIcon.vue'
import { useToast } from '@/composables/useToast'

enableAutoUnmount(afterEach)

const passthrough = { template: '<div><slot /></div>' }
const icon = { template: '<svg />' }

it('AgentAvatar renders human initials when an image is unavailable', () => {
    const avatar = mount(AgentAvatar, { props: { user: { id: 'human', name: 'Alice Adams', type: 'human' }, showTooltip: false } })
    expect(avatar.text()).toContain('AA')
})

it('AppToast presents notifications queued by a different component', async () => {
    const toast = useToast()
    const view = mount(AppToast, { global: { stubs: { Icon: icon, ToastRoot: passthrough, ToastTitle: passthrough, ToastDescription: passthrough, ToastClose: true } } })
    toast.success('Saved', 'Workspace updated')
    await view.vm.$nextTick()
    expect(view.text()).toContain('Workspace updated')
    toast.toasts.value.forEach(item => toast.dismiss(item.id))
})

it('Badge caps counts at the configured maximum', () => {
    expect(mount(Badge, { props: { count: 10, maxCount: 9 } }).text()).toContain('9+')
})

it('Button resolves a named router destination under the SPA base', async () => {
    const view = { template: '<div />' }
    const router = createRouter({ history: createMemoryHistory('/next'), routes: [
        { path: '/', component: view },
        { path: '/target', name: 'target', component: view },
    ] })
    await router.push('/')
    const button = mount(Button, { props: { to: { name: 'target' } }, global: { plugins: [router] } })
    expect(button.get('a').attributes('href')).toBe('/next/target')
    await button.get('a').trigger('click')
    await vi.waitFor(() => expect(router.currentRoute.value.name).toBe('target'))
})

it('Checkbox updates the checked model via its Reka control', async () => {
    const checkbox = mount(Checkbox, { props: { label: 'Remember me' } })
    await checkbox.get('[role="checkbox"]').trigger('click')
    expect(checkbox.emitted('update:checked')).toEqual([[true]])
})

it('ConfirmDialog confirms the typed acknowledgement', async () => {
    const dialog = mount(ConfirmDialog, {
        attachTo: document.body,
        props: { open: true, title: 'Delete', description: 'Confirm deletion', expectedInput: 'DELETE', requireInput: true },
        global: { stubs: { DialogPortal: passthrough, Icon: icon } },
    })
    await dialog.get('input').setValue('DELETE')
    const confirm = dialog.findAll('button').find(button => button.text() === 'Confirm')
    expect(confirm).toBeDefined()
    await confirm?.trigger('click')
    expect(dialog.emitted('confirm')).toHaveLength(1)
})

it('ContextMenu dispatches the selected item action', () => {
    const click = vi.fn()
    const menu = mount(ContextMenu, {
        props: { items: [[{ label: 'Copy link', click }]] },
        global: { stubs: { ContextMenuContent: passthrough, ContextMenuPortal: passthrough, ContextMenuItem: true, Icon: icon } },
    })
    menu.getComponent(ContextMenuItem).vm.$emit('select', new Event('select'))
    expect(click).toHaveBeenCalledOnce()
})

it('DropdownMenu dispatches the selected item action', () => {
    const click = vi.fn()
    const menu = mount(DropdownMenu, {
        props: { items: [[{ label: 'Sign out', click }]] },
        global: { stubs: { DropdownMenuContent: passthrough, DropdownMenuPortal: passthrough, DropdownMenuItem: true, Icon: icon } },
    })
    menu.getComponent(DropdownMenuItem).vm.$emit('select', new Event('select'))
    expect(click).toHaveBeenCalledOnce()
})

it('Icon accepts the legacy icon alias with precedence over name', () => {
    const wrapper = mount(Icon, { props: { name: 'ph:moon', icon: 'ph:sun' } })
    const sun = mount(Icon, { props: { name: 'ph:sun' } })
    const moon = mount(Icon, { props: { name: 'ph:moon' } })
    const path = wrapper.get('svg path').attributes('d')
    expect(path).toBe(sun.get('svg path').attributes('d'))
    expect(path).not.toBe(moon.get('svg path').attributes('d'))
})

it('Input emits edits and renders a server validation error', async () => {
    const input = mount(Input, { props: { label: 'Name', error: 'Required' } })
    await input.get('input').setValue('New name')
    expect(input.emitted('update:modelValue')).toEqual([['New name']])
    expect(input.text()).toContain('Required')
})

it('Modal closes through the visible close control', async () => {
    const modal = mount(Modal, { attachTo: document.body, props: { open: true, title: 'Modal' }, global: { stubs: { DialogPortal: passthrough, Icon: icon } } })
    await modal.findAll('button').find(button => button.text() === 'Close')?.trigger('click')
    expect(modal.emitted('update:open')).toEqual([[false]])
})

it('Popover exposes its open state and content', async () => {
    const popover = mount(Popover, {
        slots: { default: '<button>Open</button>', content: '<p>Details</p>' },
        global: { stubs: { PopoverPortal: passthrough } },
    })
    await popover.get('button').trigger('click')
    expect(popover.emitted('update:open')).toEqual([[true]])
    await popover.setProps({ open: true })
    // Reka loads the content component on first open.
    await vi.waitFor(() => expect(popover.text()).toContain('Details'))
})

it('PresenceRow exposes the overflow count when more users are present', () => {
    const presence = mount(PresenceRow, {
        props: { users: [{ id: '1', name: 'One' }, { id: '2', name: 'Two' }], max: 1 },
        global: { stubs: { Tooltip: passthrough, SharedAgentAvatar: true } },
    })
    expect(presence.text()).toContain('+1')
})

it('SearchInput emits the query on Enter', async () => {
    const search = mount(SearchInput, { props: { modelValue: 'query' }, global: { stubs: { Icon: icon } } })
    await search.get('input').trigger('keydown.enter')
    expect(search.emitted('search')).toEqual([['query']])
})

it('Select binds the external model and forwards a new selection', () => {
    const select = mount(Select, {
        props: { items: [{ id: 'one', name: 'First' }], modelValue: 'one', valueKey: 'id', labelKey: 'name' },
    })
    select.getComponent(SelectRoot).vm.$emit('update:modelValue', 'two')
    expect(select.emitted('update:modelValue')).toEqual([['two']])
})

it('Skeleton treats numeric dimensions as pixels', () => {
    const skeleton = mount(Skeleton, { props: { width: 42, height: 13 } })
    expect(skeleton.get('[style]').attributes('style')).toContain('width: 42px')
    expect(skeleton.get('[style]').attributes('style')).toContain('height: 13px')
})

it('Slideover emits close and respects its left placement', async () => {
    const drawer = mount(Slideover, { attachTo: document.body, props: { open: true, title: 'Drawer', side: 'left' }, global: { stubs: { DialogPortal: passthrough, Icon: icon } } })
    expect(drawer.get('[role="dialog"]').classes()).toContain('left-0')
    await drawer.findAll('button').find(button => button.text() === 'Close')?.trigger('click')
    expect(drawer.emitted('update:open')).toEqual([[false]])
})

it('Tooltip honors the legacy delay override', () => {
    const tooltip = mount(Tooltip, { props: { delayOpen: 225, delayDuration: 100 }, global: { stubs: { TooltipRoot: true } } })
    expect(tooltip.getComponent(TooltipRoot).props('delayDuration')).toBe(225)
})

it('WorkspaceIcon falls back to the neutral style for an unknown color', () => {
    const fallback = mount(WorkspaceIcon, { props: { color: 'other' }, global: { stubs: { Icon: icon } } })
    const neutral = mount(WorkspaceIcon, { props: { color: 'neutral' }, global: { stubs: { Icon: icon } } })
    expect(fallback.classes()).toEqual(neutral.classes())
})
