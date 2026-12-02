import { expect, it, vi } from 'vitest'
import { collectPages } from './queries'

it('passes server cursors unchanged until the directory is complete', async () => {
  const load = vi.fn()
    .mockResolvedValueOnce({ data: ['a'], meta: { next_cursor: 'first-token' } })
    .mockResolvedValueOnce({ data: ['b'], meta: { next_cursor: null } })

  await expect(collectPages(load)).resolves.toEqual(['a', 'b'])
  expect(load.mock.calls).toEqual([[undefined], ['first-token']])
})

it('rejects repeated cursors instead of repeating requests indefinitely', async () => {
  const load = vi.fn().mockResolvedValue({ data: ['a'], meta: { next_cursor: 'repeated' } })
  await expect(collectPages(load)).rejects.toThrow('repeated cursor')
  expect(load).toHaveBeenCalledTimes(2)
})
