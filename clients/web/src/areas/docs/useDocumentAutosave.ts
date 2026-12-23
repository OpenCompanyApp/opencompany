import { onScopeDispose, reactive } from 'vue'
import { ApiError } from '@/api/errors'
import type { DocumentTarget } from './mutations'
import type { DocumentRecord } from './types'

export type SaveStatus = 'idle' | 'saving' | 'saved' | 'error' | 'conflict'

interface PendingSave extends DocumentTarget {
  html: string
  baseVersion: string
}

interface Draft {
  target: DocumentTarget
  html: string | null
  version: string
  pending: boolean
  status: SaveStatus
}

const key = ({ workspace, document }: DocumentTarget) => JSON.stringify([workspace, document])

export function isDocumentConflict(error: unknown): boolean {
  return error instanceof ApiError && [409, 412, 428].includes(error.status)
}

/**
 * Each document has at most one content write in flight. A draft belongs to
 * the workspace, ID and version the editor was showing when it was made.
 * Navigation or a background query cannot retarget or rebase that draft.
 */
export function useDocumentAutosave(write: (save: PendingSave) => Promise<DocumentRecord>, delay = 1500) {
  const drafts = reactive(new Map<string, Draft>())
  const pendingTimers = new Map<string, ReturnType<typeof setTimeout>>()
  const statusTimers = new Map<string, ReturnType<typeof setTimeout>>()
  const requests = new Map<string, Promise<void>>()
  let disposed = false

  const cancelTimer = (timers: typeof pendingTimers, id: string) => {
    clearTimeout(timers.get(id))
    timers.delete(id)
  }

  function send(id: string): Promise<void> {
    const active = requests.get(id)
    if (active) return active
    const draft = drafts.get(id)
    if (disposed || !draft?.pending || draft.html === null || draft.status === 'conflict') return Promise.resolve()

    draft.pending = false
    const request = write({ ...draft.target, html: draft.html, baseVersion: draft.version })
      .then(record => {
        if (drafts.get(id) !== draft) return
        draft.version = record.version
        if (draft.pending) return

        draft.html = null
        draft.status = 'saved'
        statusTimers.set(id, setTimeout(() => {
          if (draft.status === 'saved') drafts.delete(id)
          statusTimers.delete(id)
        }, 2000))
      })
      .catch(error => {
        if (drafts.get(id) !== draft) return
        draft.status = isDocumentConflict(error) ? 'conflict' : 'error'
        cancelTimer(pendingTimers, id)
      })
      .finally(() => {
        requests.delete(id)
        if (draft.pending && draft.status === 'saving' && !pendingTimers.has(id)) void send(id)
      })
    requests.set(id, request)
    return request
  }

  function edit(target: DocumentTarget, version: string, html: string) {
    const id = key(target)
    cancelTimer(statusTimers, id)
    if (!drafts.has(id)) drafts.set(id, { target, version, html, pending: false, status: 'idle' })
    const draft = drafts.get(id)!
    if (draft.html === null) draft.version = version
    draft.html = html
    if (draft.status === 'conflict') return

    draft.pending = true
    draft.status = 'saving'
    cancelTimer(pendingTimers, id)
    pendingTimers.set(id, setTimeout(() => {
      pendingTimers.delete(id)
      void send(id)
    }, delay))
  }

  async function flush(target: DocumentTarget) {
    const id = key(target)
    cancelTimer(pendingTimers, id)
    await requests.get(id)
    const draft = drafts.get(id)
    if (draft?.status === 'saving') await send(id)
  }

  function discard(target: DocumentTarget) {
    const id = key(target)
    cancelTimer(pendingTimers, id)
    cancelTimer(statusTimers, id)
    drafts.delete(id)
  }

  /** Save every draft. False when text is left that exists only here. */
  async function flushAll() {
    await Promise.all([...drafts.values()].map(draft => flush(draft.target)))
    return [...drafts.values()].every(draft => draft.html === null)
  }

  function discardAll() {
    for (const { target } of [...drafts.values()]) discard(target)
  }

  onScopeDispose(() => {
    disposed = true
    for (const id of drafts.keys()) {
      cancelTimer(pendingTimers, id)
      cancelTimer(statusTimers, id)
    }
    drafts.clear()
  })

  return {
    edit,
    flush,
    flushAll,
    discard,
    discardAll,
    draft: (target: DocumentTarget) => drafts.get(key(target)),
  }
}
