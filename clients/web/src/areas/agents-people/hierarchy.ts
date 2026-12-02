import type { Agent, Person } from './queries'

export interface OrgNode {
  id: string
  name: string
  avatar_url: string | null
  type: 'human' | 'agent'
  agent_type: string | null
  brain: string | null
  status: string | null
  current_task: string | null
  email: string | null
  manager_id: string | null
  children: OrgNode[]
}

/** Build a forest from both directories. Every member remains reachable even with old cyclic reporting data. */
export function buildHierarchy(people: Person[], agents: Agent[]) {
  const members: OrgNode[] = [
    ...people.map((person): OrgNode => ({
      ...person,
      type: 'human', agent_type: null, brain: null, status: null, current_task: null, manager_id: null, children: [],
    })),
    ...agents.filter(agent => !agent.is_ephemeral && agent.agent_type !== 'system')
      .map((agent): OrgNode => ({ ...agent, type: 'agent', email: null, children: [] })),
  ].sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id))

  const byId = new Map(members.map(member => [member.id, member]))
  const roots: OrgNode[] = []
  for (const member of members) {
    const manager = member.manager_id ? byId.get(member.manager_id) : undefined
    const seen = new Set([member.id])
    let next = manager
    while (next && !seen.has(next.id)) {
      seen.add(next.id)
      next = next.manager_id ? byId.get(next.manager_id) : undefined
    }

    if (manager && !next) manager.children.push(member)
    else roots.push(member)
  }
  return { roots, members }
}
