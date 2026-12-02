import { describe, expect, it } from 'vitest'
import { buildHierarchy } from './hierarchy'
import type { Agent, Person } from './queries'

const owner: Person = {
  id: 'human', name: 'Owner', email: null, avatar_url: null, presence: null,
  created_at: '2026-12-01T00:00:00Z', last_seen_at: null,
}
function agent(id: string, manager_id: string, fields: Partial<Agent> = {}): Agent {
  return {
    id, manager_id, name: id, workspace_id: 'workspace', status: 'idle',
    agent_type: 'writer', avatar_url: null, brain: null, presence: null,
    current_task: null, awaiting_approval_id: null, awaiting_delegation_ids: [],
    bootstrapped_at: null, created_at: owner.created_at, docs_folder_id: null, is_ephemeral: false,
    has_computer: false, last_seen_at: null, must_wait_for_approval: false,
    sleeping_reason: null, sleeping_until: null, ...fields,
  }
}

describe('organization hierarchy', () => {
  it('nests reports and filters internal and ephemeral agents', () => {
    const { roots, members } = buildHierarchy([owner], [
      agent('report', owner.id), agent('system', owner.id, { agent_type: 'system' }),
      agent('ephemeral', owner.id, { is_ephemeral: true }),
    ])
    expect(members).toHaveLength(2)
    expect(roots[0].children.map(node => node.id)).toEqual(['report'])
  })

  it('keeps cyclic and orphaned reports reachable', () => {
    const { roots } = buildHierarchy([], [agent('a', 'b'), agent('b', 'a'), agent('c', 'unknown')])
    expect(roots.map(node => node.id)).toEqual(['a', 'b', 'c'])
    expect(roots.every(node => !node.children.length)).toBe(true)
  })
})
