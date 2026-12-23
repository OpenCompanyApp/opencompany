import { effectScope } from 'vue'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ApiError } from '@/api/errors'
import { useDocumentAutosave } from './useDocumentAutosave'
import type { DocumentRecord } from './types'

const target = { workspace: 'workspace', document: 'document' }

function record(version: string): DocumentRecord {
  return {
    id: 'document', version, title: 'Document', content: '', content_format: 'html',
    author: null, color: null, icon: null, parent_id: null, is_folder: false,
    is_system: false, created_at: null, updated_at: null, deleted_at: null,
  }
}

afterEach(() => vi.useRealTimers())

describe('document autosave', () => {
  it('keeps an edit scoped to the document and version it came from', async () => {
    vi.useFakeTimers()
    const scope = effectScope()
    const write = vi.fn().mockResolvedValue(record('v2'))
    const save = scope.run(() => useDocumentAutosave(write))!
    const second = { ...target, document: 'other' }

    save.edit(target, 'v1', '<p>First</p>')
    save.edit(second, 'other-v1', '<p>Second</p>')
    await vi.advanceTimersByTimeAsync(1500)

    expect(write.mock.calls).toEqual([
      [{ ...target, baseVersion: 'v1', html: '<p>First</p>' }],
      [{ ...second, baseVersion: 'other-v1', html: '<p>Second</p>' }],
    ])
    scope.stop()
  })

  it('sends a newer draft only after the previous write provides the next token', async () => {
    vi.useFakeTimers()
    const scope = effectScope()
    let complete!: (value: DocumentRecord) => void
    const write = vi.fn().mockImplementationOnce(() => new Promise(resolve => { complete = resolve }))
      .mockResolvedValue(record('v3'))
    const save = scope.run(() => useDocumentAutosave(write))!

    save.edit(target, 'v1', '<p>One</p>')
    await vi.advanceTimersByTimeAsync(1500)
    save.edit(target, 'v1', '<p>Two</p>')
    await vi.advanceTimersByTimeAsync(1500)
    expect(write).toHaveBeenCalledTimes(1)

    complete(record('v2'))
    await vi.advanceTimersByTimeAsync(0)
    expect(write).toHaveBeenLastCalledWith({ ...target, html: '<p>Two</p>', baseVersion: 'v2' })
    scope.stop()
  })

  it('keeps unsaved HTML after a conflict even when the detail query refetches', async () => {
    vi.useFakeTimers()
    const scope = effectScope()
    const write = vi.fn().mockRejectedValue(new ApiError('Changed', 'precondition_failed', 412))
    const save = scope.run(() => useDocumentAutosave(write))!

    save.edit(target, 'v1', '<p>Local</p>')
    await vi.advanceTimersByTimeAsync(1500)
    expect(save.draft(target)).toMatchObject({ status: 'conflict', html: '<p>Local</p>' })

    save.edit(target, 'external-v2', '<p>Keep this draft</p>')
    await vi.advanceTimersByTimeAsync(3000)
    expect(save.draft(target)).toMatchObject({ status: 'conflict', html: '<p>Keep this draft</p>' })
    expect(write).toHaveBeenCalledTimes(1)
    scope.stop()
  })

  it('reports a draft that could not be saved until it is discarded', async () => {
    const scope = effectScope()
    const write = vi.fn().mockResolvedValueOnce(record('v2')).mockRejectedValue(new ApiError('Offline', 'network_error', 0))
    const save = scope.run(() => useDocumentAutosave(write))!

    save.edit(target, 'v1', '<p>Saved</p>')
    expect(await save.flushAll()).toBe(true)
    save.edit(target, 'v2', '<p>Lost</p>')
    expect(await save.flushAll()).toBe(false)
    expect(save.draft(target)?.html).toBe('<p>Lost</p>')

    save.discardAll()
    expect(save.draft(target)).toBeUndefined()
    expect(await save.flushAll()).toBe(true)
    scope.stop()
  })
})
