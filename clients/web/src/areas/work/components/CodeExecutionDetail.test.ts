import { flushPromises, mount } from '@vue/test-utils'
import { defineComponent } from 'vue'
import { expect, it, vi } from 'vitest'
import CodeExecutionDetail from './CodeExecutionDetail.vue'

const { push } = vi.hoisted(() => ({ push: vi.fn() }))
vi.mock('vue-router', () => ({ useRouter: () => ({ push }) }))
vi.mock('@/components/monaco/MonacoEditor.vue', () => ({
    __esModule: true,
    default: {
        props: { modelValue: String, language: String, readonly: Boolean },
        template: '<textarea :value="modelValue" :data-language="language" :readonly="readonly" />',
    },
}))

it('loads read-only Monaco views of the original source inline and in fullscreen', async () => {
    const source = 'puts "recorded output"'
    const view = mount(CodeExecutionDetail, {
        props: { code: source, result: 'recorded output' },
        global: {
            stubs: {
                Icon: true,
                Modal: defineComponent({ props: { open: Boolean }, template: '<section v-if="open"><slot /></section>' }),
            },
        },
    })
    await flushPromises()
    expect(view.get('textarea').element.value).toBe(source)
    expect(view.get('textarea').attributes('readonly')).toBeDefined()
    await view.get('button[title="Open in fullscreen"]').trigger('click')
    await flushPromises()
    const editors = view.findAll<HTMLTextAreaElement>('textarea')
    expect(editors).toHaveLength(2)
    for (const editor of editors) {
        expect(editor.element.readOnly).toBe(true)
        expect(editor.element.value).toBe(source)
        expect(editor.attributes('data-language')).toBe('ruby')
    }
    await view.get('button[title="Open in Code Console"]').trigger('click')
    expect(sessionStorage.getItem('code-console-code')).toBe(source)
    expect(push).toHaveBeenCalledWith({ name: 'developer-code-console' })
    sessionStorage.removeItem('code-console-code')
})
