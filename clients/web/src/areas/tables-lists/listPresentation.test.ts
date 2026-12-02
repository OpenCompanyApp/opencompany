import { describe, expect, it } from 'vitest'
import { moveItem, threadComments } from './listPresentation'
import type { ListItem, Schema } from './types'

const comment = (id: string, parent_id: string | null): Schema['ListComment'] => ({
  id, parent_id, item_id: 'item', author_id: 'actor', content: id, created_at: null, updated_at: null,
})

const item = (id: string, parent_id: string, status: string, position: number): ListItem => ({
  id, parent_id, status, position, title: id, priority: 'medium', description: '', is_folder: false,
  assignee_id: null, creator_id: null, channel_id: null, collaborator_ids: [], collaborators: [],
  estimated_cost: null, due_date: null, completed_at: null, deleted_at: null, created_at: null, updated_at: null,
})

describe('list presentation', () => {
  it('links replies after paging even when a reply precedes its parent in the input', () => {
    const [root] = threadComments([comment('reply', 'root'), comment('root', null)], new Map())
    expect(root.id).toBe('root')
    expect(root.replies.map(reply => reply.id)).toEqual(['reply'])
  })

  it('translates a filtered board drop into positions for the same project only', () => {
    const moved = item('moved', 'project', 'backlog', 1)
    const hidden = item('hidden', 'project', 'ready', 0)
    const otherProject = item('other', 'elsewhere', 'ready', 1)
    const next = item('next', 'project', 'ready', 2)
    const all = [moved, hidden, otherProject, next]
    expect(moveItem(all, [moved, otherProject, next], moved.id, 'ready', 1))
      .toEqual([{ id: 'moved', status: 'ready', position: 1 }])
  })
})
