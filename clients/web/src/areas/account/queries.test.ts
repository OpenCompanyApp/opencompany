import { describe, expect, it } from 'vitest'
import { paletteSearch } from './queries'

describe('command palette search scope', () => {
  it('uses the workspace resource indexes for ordinary queries', () => {
    expect(paletteSearch('  launch plan ', 'commands')).toEqual({
      term: 'launch plan',
      types: ['channels', 'users', 'documents', 'messages', 'tasks'],
      agentsOnly: false,
    })
  })

  it('lets an explicit prefix override the selected tab', () => {
    expect(paletteSearch('# operations', 'agents')).toEqual({ term: 'operations', types: ['channels'], agentsOnly: false })
    expect(paletteSearch('@release', 'channels')).toEqual({ term: 'release', types: ['users'], agentsOnly: true })
  })

  it('treats a prefix without a term as a local shortcut', () => {
    expect(paletteSearch(' @ ', 'commands').term).toBe('')
  })
})
