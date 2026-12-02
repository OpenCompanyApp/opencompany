import { expect, it, vi } from 'vitest'
import { collectPages, nextPageCursor } from './pagination'

it('passes opaque cursors unchanged, including across empty pages', async () => {
  const load = vi.fn()
    .mockResolvedValueOnce({ data: ['a'], meta: { next_cursor: 'first+/=' } })
    .mockResolvedValueOnce({ data: [], meta: { next_cursor: 'second+/=' } })
    .mockResolvedValueOnce({ data: ['b'], meta: { next_cursor: null } })

  await expect(collectPages(new AbortController().signal, load)).resolves.toEqual(['a', 'b'])
  expect(load.mock.calls).toEqual([[undefined], ['first+/='], ['second+/=']])
})

it('rejects a cursor cycle before requesting a page twice', async () => {
  const load = vi.fn()
    .mockResolvedValueOnce({ data: [], meta: { next_cursor: 'first' } })
    .mockResolvedValueOnce({ data: [], meta: { next_cursor: 'second' } })
    .mockResolvedValueOnce({ data: [], meta: { next_cursor: 'first' } })

  await expect(collectPages(new AbortController().signal, load)).rejects.toThrow('repeated cursor')
  expect(load.mock.calls).toEqual([[undefined], ['first'], ['second']])
})

it('rejects a failed traversal without returning a partial snapshot', async () => {
  const failure = new Error('Second page failed')
  const load = vi.fn()
    .mockResolvedValueOnce({ data: ['a'], meta: { next_cursor: 'second' } })
    .mockRejectedValueOnce(failure)

  await expect(collectPages(new AbortController().signal, load)).rejects.toBe(failure)
})

it('cancels traversal even if the in-flight loader still resolves', async () => {
  const request = new AbortController()
  const load = vi.fn(async () => {
    request.abort()
    return { data: ['stale'], meta: { next_cursor: 'second' } }
  })

  await expect(collectPages(request.signal, load)).rejects.toBe(request.signal.reason)
  expect(load).toHaveBeenCalledOnce()
  await expect(collectPages(request.signal, load)).rejects.toBe(request.signal.reason)
  expect(load).toHaveBeenCalledOnce()
})

it('stops infinite reads before fetching a cursor already present in the cache', () => {
  const page = { meta: { next_cursor: 'first+/=' } }
  expect(nextPageCursor(page, [page], undefined, [undefined])).toBe('first+/=')
  expect(nextPageCursor(page, [page], 'second', [undefined, 'first+/=', 'second'])).toBeUndefined()
})
