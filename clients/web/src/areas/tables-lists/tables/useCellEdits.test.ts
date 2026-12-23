import { describe, expect, it, vi } from 'vitest'
import type { DataTableRow, Schema } from '../types'
import { RowConflict } from './rowConflict'
import { useCellEdits } from './useCellEdits'

const row = (version: string, data: Record<string, unknown>): DataTableRow => ({
  id: 'row', table_id: 'table', version, data, created_at: null, updated_at: null, deleted_at: null, created_by: null,
})
const conflict = (current: DataTableRow) => new RowConflict({
  message: 'Changed', code: 'precondition_failed', current, conflicts: ['status'],
} satisfies Schema['TableRowConflict'])

describe('useCellEdits', () => {
  it('builds a second edit of a cell on the first one while the page still shows the old row', async () => {
    const save = vi.fn(async (_: DataTableRow, version: string) => row(`${version}+`, {}))
    const edits = useCellEdits(save)
    const shown = row('v1', { status: 'Open' })
    void edits.update({ row: shown, column: 'status', value: 'Won' })
    const second = edits.update({ row: shown, column: 'status', value: 'Lost' })
    expect(edits.withPending([shown])[0].data).toEqual({ status: 'Lost' })
    await second
    expect(save.mock.calls.map(([, version, body]: unknown[]) => [version, body])).toEqual([
      ['v1', { data: { status: 'Won' }, replace: false }],
      ['v1+', { data: { status: 'Lost' }, replace: false }],
    ])
    expect(edits.withPending([shown])[0]).toBe(shown)

    // A version from someone else starts again from what the page shows.
    await edits.update({ row: row('v9', {}), column: 'status', value: 'Paid' })
    expect(save.mock.lastCall?.[1]).toBe('v9')
  })

  it('keeps the entered value of a conflict until the person chooses', async () => {
    const current = row('v2', { status: 'Lost' })
    const save = vi.fn(async (): Promise<DataTableRow> => { throw conflict(current) })
    const edits = useCellEdits(save)
    await edits.update({ row: row('v1', { status: 'Open' }), column: 'status', value: 'Won' })
    expect(edits.conflicts.value).toMatchObject([{ edit: { value: 'Won' }, current }])

    save.mockResolvedValueOnce(row('v3', { status: 'Won' }))
    edits.resolve('mine')
    expect(edits.conflicts.value).toEqual([])
    await vi.waitFor(() => expect(save).toHaveBeenLastCalledWith(
      expect.objectContaining({ version: 'v2' }), 'v2', { data: { status: 'Won' }, replace: false },
    ))

    await edits.update({ row: row('v1', {}), column: 'status', value: 'Won' })
    save.mockClear()
    edits.resolve('theirs')
    expect(edits.conflicts.value).toEqual([])
    expect(save).not.toHaveBeenCalled()
  })
})
