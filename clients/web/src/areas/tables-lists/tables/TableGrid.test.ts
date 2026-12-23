import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import Checkbox from '@/components/shared/Checkbox.vue'
import TableGrid from './TableGrid.vue'
import type { DataTableColumn, DataTableRow } from '../types'

const column: DataTableColumn = { id: 'value', table_id: 'table', name: 'Value', type: 'number', order: 0, required: false, options: null }
const row = (id: string, value: number): DataTableRow => ({
  id, table_id: 'table', version: 'v1', data: { value }, created_at: null, updated_at: null, deleted_at: null, created_by: null,
})

describe('TableGrid', () => {
  it('limits select-all to visible rows and clears stale selections when the page moves', async () => {
    const wrapper = mount(TableGrid, {
      props: { rows: [row('one', 1), row('two', 2)], columns: [column], sort: null },
      global: { stubs: { Checkbox: true, DropdownMenu: true, ConfirmDialog: true, TableCell: true, Icon: true } },
    })
    wrapper.findComponent(Checkbox).vm.$emit('update:checked', true)
    expect(wrapper.emitted('selectionChange')?.at(-1)).toEqual([['one', 'two']])
    await wrapper.setProps({ rows: [row('three', 3)] })
    expect(wrapper.emitted('selectionChange')?.at(-1)).toEqual([[]])
  })
})
