import { ref, shallowReactive } from 'vue'
import type { DataTableRow, Schema } from '../types'
import { RowConflict } from './rowConflict'

/** A new value for one cell, with the row as the person saw it. */
export interface CellEdit {
  row: DataTableRow
  column: string
  value: unknown
}

/** An edit that was not saved, with the row as it is now. */
export interface CellConflict {
  edit: CellEdit
  current: DataTableRow
}

type Save = (row: DataTableRow, version: string, body: Schema['TableRowUpdate']) => Promise<DataTableRow>

const cellKey = ({ row, column }: CellEdit) => `${row.id}/${column}`

/**
 * Save cell edits and keep each entered value on screen until its save is done.
 * `save` reports every failure except a conflict, which waits here for a choice.
 */
export function useCellEdits(save: Save) {
  const pending = shallowReactive(new Map<string, CellEdit>())
  const conflicts = ref<CellConflict[]>([])
  const queue = new Map<string, Promise<void>>()
  const ownVersions = new Map<string, string[]>()

  async function send(edit: CellEdit) {
    const key = cellKey(edit)
    // The person can edit a cell again before the page shows the first save.
    // The new edit then continues from that save, not from the version on screen.
    const own = ownVersions.get(key)
    const versions = own?.includes(edit.row.version) ? own : [edit.row.version]
    try {
      const saved = await save(edit.row, versions.at(-1)!, { data: { [edit.column]: edit.value }, replace: false })
      ownVersions.set(key, [...versions, saved.version])
    } catch (error) {
      if (error instanceof RowConflict) {
        const others = conflicts.value.filter(conflict => cellKey(conflict.edit) !== key)
        conflicts.value = [...others, { edit, current: error.answer.current }]
      }
    } finally {
      if (pending.get(key) === edit) pending.delete(key)
    }
  }

  function update(edit: CellEdit): Promise<void> {
    const key = cellKey(edit)
    pending.set(key, edit)
    const turn = (queue.get(key) ?? Promise.resolve()).then(() => send(edit))
    queue.set(key, turn)
    return turn
  }

  /** Answer the first conflict. Their value is already saved, so only "mine" sends something. */
  function resolve(keep: 'theirs' | 'mine') {
    const conflict = conflicts.value.shift()
    if (conflict && keep === 'mine') void update({ ...conflict.edit, row: conflict.current })
  }

  /** Show the values that are still being saved. */
  function withPending(rows: DataTableRow[]): DataTableRow[] {
    const edits = [...pending.values()]
    return rows.map((row) => {
      const own = edits.filter(edit => edit.row.id === row.id)
      return own.length
        ? { ...row, data: { ...row.data, ...Object.fromEntries(own.map(edit => [edit.column, edit.value])) } }
        : row
    })
  }

  return { conflicts, update, resolve, withPending }
}
