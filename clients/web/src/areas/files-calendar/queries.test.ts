import { describe, expect, it, vi } from 'vitest'
import { collectPages } from './queries'

describe('collectPages', () => {
  it('passes each opaque cursor through and returns every page in order', async () => {
    const load = vi.fn()
      .mockResolvedValueOnce({ data: ['a'], meta: { next_cursor: 'opaque-a' } })
      .mockResolvedValueOnce({ data: ['b'], meta: { next_cursor: 'opaque-b' } })
      .mockResolvedValueOnce({ data: ['c'], meta: { next_cursor: null } })

    await expect(collectPages(load)).resolves.toEqual(['a', 'b', 'c'])
    expect(load.mock.calls).toEqual([[undefined], ['opaque-a'], ['opaque-b']])
  })

  it('keeps a failed snapshot out of the query cache', async () => {
    const failure = new Error('Second page failed')
    const load = vi.fn()
      .mockResolvedValueOnce({ data: ['first'], meta: { next_cursor: 'second' } })
      .mockRejectedValueOnce(failure)

    await expect(collectPages(load)).rejects.toBe(failure)
  })
})
