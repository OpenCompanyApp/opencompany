import { describe, expect, it, vi } from 'vitest'
import { collectPages, listKey, tableKey } from './queries'

describe('workspace table and list queries', () => {
  it('passes opaque cursors through and includes every page in order', async () => {
    const load = vi.fn(async (cursor?: string) => cursor
      ? { data: ['second'], meta: { next_cursor: null, prev_cursor: 'previous', has_more: false } }
      : { data: ['first'], meta: { next_cursor: 'opaque-cursor', prev_cursor: null, has_more: true } })

    await expect(collectPages(load)).resolves.toEqual(['first', 'second'])
    expect(load.mock.calls).toEqual([[undefined], ['opaque-cursor']])
  })

  it('uses the workspace ID in every cache prefix', () => {
    expect(tableKey('workspace-1', 'table-1', 'columns')).toEqual(['workspace', 'workspace-1', 'tables', 'table-1', 'columns'])
    expect(tableKey('workspace-2', 'table-1')).not.toEqual(tableKey('workspace-1', 'table-1'))
    expect(listKey('workspace-1', 'comments', 'item-1')).not.toEqual(listKey('workspace-1', 'comments', 'item-2'))
  })
})
