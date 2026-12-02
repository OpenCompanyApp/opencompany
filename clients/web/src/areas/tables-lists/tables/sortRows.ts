import type { DataTableColumn, DataTableRow } from '../types'

export interface RowSort {
  column: string
  direction: 'asc' | 'desc'
}

/** Compare persisted cell values with the column's type, without mutating the query cache. */
export function sortRows(rows: DataTableRow[], column: DataTableColumn, direction: RowSort['direction']): DataTableRow[] {
  return [...rows].sort((a, b) => {
    const left = a.data[column.id]
    const right = b.data[column.id]

    let comparison: number
    if (left == null || right == null) {
      comparison = Number(left == null) - Number(right == null)
    } else if (column.type === 'number') {
      comparison = Number(left) - Number(right)
    } else if (column.type === 'date') {
      comparison = Date.parse(String(left)) - Date.parse(String(right))
    } else if (column.type === 'checkbox') {
      comparison = Number(Boolean(left)) - Number(Boolean(right))
    } else {
      comparison = String(left).localeCompare(String(right))
    }

    return direction === 'asc' ? comparison : -comparison
  })
}
