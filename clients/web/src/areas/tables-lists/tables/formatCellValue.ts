import type { DataTableColumn } from '../types'

/** Show a cell as plain text. */
export function formatCellValue(value: unknown, type?: DataTableColumn['type']): string {
  if (value === null || value === undefined || value === '') return '-'
  if (type === 'checkbox') return value ? 'Yes' : 'No'
  if (type === 'multiselect' && Array.isArray(value)) return value.join(', ')
  if (type === 'date') {
    try { return new Date(String(value)).toLocaleDateString() } catch { return String(value) }
  }
  return String(value)
}
