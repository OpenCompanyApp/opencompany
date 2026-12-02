import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'
import ExecutionTrace from './ExecutionTrace.vue'
import type { TaskStep } from '../types'

it('expands a versioned checkpoint and forwards read-only Ruby and bridge telemetry to the viewer', async () => {
  const step: TaskStep = {
    id: 'step',
    task_id: 'task',
    description: 'Executed Ruby',
    status: 'completed',
    step_type: 'action',
    created_at: null,
    updated_at: null,
    started_at: '2026-12-01T10:00:00Z',
    completed_at: '2026-12-01T10:00:01Z',
    metadata: {
      tool: 'CodeExec',
      arguments: { code: 'puts "done"' },
      result: 'done',
      code_meta: { bridge_calls: [{ path: 'docs.list', duration_ms: 10, status: 'ok' }] },
    },
  }

  const wrapper = mount(ExecutionTrace, {
    props: { steps: [step] },
    global: { stubs: ['Icon', 'CodeExecutionDetail'] },
  })
  const row = wrapper.findAll('button').find(button => button.text().includes('Executed Ruby'))
  expect(row).toBeDefined()
  expect(wrapper.findComponent({ name: 'CodeExecutionDetail' }).exists()).toBe(false)
  await row!.trigger('click')
  const detail = wrapper.findComponent({ name: 'CodeExecutionDetail' })
  expect(detail.exists()).toBe(true)
  expect(detail.props('code')).toBe('puts "done"')
  expect(detail.props('codeMeta')).toEqual(step.metadata && !Array.isArray(step.metadata) ? step.metadata.code_meta : undefined)
  await row!.trigger('click')
  expect(wrapper.findComponent({ name: 'CodeExecutionDetail' }).exists()).toBe(false)
})
