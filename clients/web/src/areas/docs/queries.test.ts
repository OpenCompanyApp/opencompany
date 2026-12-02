import { expect, it, vi } from 'vitest'
import { collectPages, docsKeys } from './queries'

it('collects tree pages using each opaque cursor exactly as issued', async () => {
  const load = vi.fn()
    .mockResolvedValueOnce({ data: ['folder'], meta: { next_cursor: 'cursor-2' } })
    .mockResolvedValueOnce({ data: ['child'], meta: { next_cursor: null } })

  expect(await collectPages(load)).toEqual(['folder', 'child'])
  expect(load.mock.calls).toEqual([[undefined], ['cursor-2']])
  expect(docsKeys.comments('a', 'doc')).not.toEqual(docsKeys.comments('b', 'doc'))
})
