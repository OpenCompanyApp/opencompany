import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'
import type { components } from '@/api/schema'
import ConsoleOutput from './ConsoleOutput.vue'

const diagnostic: components['schemas']['ConsoleExecution'] = {
    id: 'execution-id',
    validated_only: true,
    output: '',
    output_truncated: false,
    return_value: null,
    execution_time_ms: 21,
    cpu_time_ms: null,
    peak_memory_bytes: 4096,
    error: {
        type: 'syntax_error',
        message: 'Unexpected end',
        line: 2,
        column: 3,
        suggestion: 'Close the method.',
        retryable: false,
        effect_status: 'none',
    },
}

it('shows validation diagnostics and separates request failures from runtime output', async () => {
    const view = mount(ConsoleOutput, {
        props: { result: diagnostic, requestError: '' },
        global: { stubs: { Icon: true } },
    })
    expect(view.text()).toContain('[syntax_error] at 2:3: Unexpected end')
    expect(view.text()).toContain('4.0 KB peak')
    expect(view.text()).not.toContain('Validation passed')
    await view.setProps({ result: { ...diagnostic, error: null } })
    expect(view.text()).toContain('Validation passed')
    await view.setProps({ result: null, requestError: 'Network unavailable' })
    expect(view.get('[role=alert]').text()).toBe('Network unavailable')
    await view.get('[aria-label="Clear output"]').trigger('click')
    expect(view.emitted('clear')).toHaveLength(1)
})
