import type { Middleware } from 'openapi-fetch'
import type { Schema } from '../types'

/** Another person changed a cell that this edit also changes. Nothing was saved. */
export class RowConflict extends Error {
  constructor(readonly answer: Schema['TableRowConflict']) {
    super(answer.message)
    this.name = 'RowConflict'
  }
}

/** Keep the current row from the answer. The client's own error has only the message and the code. */
export const readRowConflict: Middleware = {
  async onResponse({ response }) {
    if (response.status === 412) throw new RowConflict(await response.json())
  },
}
