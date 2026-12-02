import { describe, expect, it } from 'vitest'
import { listKey, tableKey } from './queries'

describe('workspace table and list queries', () => {
  it('uses the workspace ID in every cache prefix', () => {
    expect(tableKey('workspace-1', 'table-1', 'columns')).toEqual(['workspace', 'workspace-1', 'tables', 'table-1', 'columns'])
    expect(tableKey('workspace-2', 'table-1')).not.toEqual(tableKey('workspace-1', 'table-1'))
    expect(listKey('workspace-1', 'comments', 'item-1')).not.toEqual(listKey('workspace-1', 'comments', 'item-2'))
  })
})
