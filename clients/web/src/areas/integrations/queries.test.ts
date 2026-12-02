import { expect, it, vi } from 'vitest'
import { allPages, providerKind } from './queries'

it('uses each cursor unchanged and stops at the last page', async () => {
  const load = vi.fn<(cursor?: string) => Promise<{ data: string[]; meta: { next_cursor: string | null } }>>()
    .mockResolvedValueOnce({ data: ['a'], meta: { next_cursor: 'opaque-cursor' } })
    .mockResolvedValueOnce({ data: ['b'], meta: { next_cursor: null } })

  await expect(allPages(load)).resolves.toEqual(['a', 'b'])
  expect(load.mock.calls).toEqual([[undefined], ['opaque-cursor']])
  expect(providerKind('web-providers')).toBe('web')
  expect(providerKind('ai-models')).toBe('ai')
})
