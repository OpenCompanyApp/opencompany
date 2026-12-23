import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import TableCell from './TableCell.vue'
import type { DataTableColumn, DataTableRow } from '../types'

const column = (type: DataTableColumn['type']): DataTableColumn => ({
  id: 'value', table_id: 'table', name: 'Value', type, order: 0, required: false, options: null,
})
const row = (version: string, value: unknown): DataTableRow => ({
  id: 'row', table_id: 'table', version, data: { value }, created_at: null, updated_at: null, deleted_at: null, created_by: null,
})

describe('TableCell', () => {
  it('keeps the typed text and the version it is based on when the row changes meanwhile', async () => {
    const wrapper = mount(TableCell, { props: { column: column('text'), row: row('v1', 'Open') }, attachTo: document.body })
    const input = wrapper.get('input')
    input.element.focus()
    await input.setValue('Won')
    await wrapper.setProps({ row: row('v2', 'Lost') })
    expect(input.element.value).toBe('Won')

    input.element.blur()
    expect(wrapper.emitted('update')).toMatchObject([[{ row: { version: 'v1' }, column: 'value', value: 'Won' }]])
    await wrapper.vm.$nextTick()
    expect(input.element.value).toBe('Lost')
    wrapper.unmount()
  })

  it.each(['text', 'number', 'email'] as const)('saves nothing when a person leaves an empty %s cell', async (type) => {
    const wrapper = mount(TableCell, { props: { column: column(type), row: row('v1', null) }, attachTo: document.body })
    if (type === 'email') await wrapper.get('button').trigger('click')
    await wrapper.vm.$nextTick()
    const input = wrapper.get('input')
    input.element.focus()
    input.element.blur()
    expect(wrapper.emitted('update')).toBeUndefined()
    wrapper.unmount()
  })
})
