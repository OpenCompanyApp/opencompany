import type { User } from '@/types'
import type { ListComment, ListItem, ListStatus, Schema } from './types'

/** Thread the flat, ordered cursor collection by parent ID once all pages are available. */
export function threadComments(comments: Schema['ListComment'][], people: Map<string, User>): ListComment[] {
  const byId = new Map<string, ListComment>(comments.map(comment => [
    comment.id, { ...comment, author: people.get(comment.author_id), replies: [] },
  ]))
  const roots: ListComment[] = []
  for (const comment of byId.values()) {
    const parent = comment.parent_id ? byId.get(comment.parent_id) : undefined
    if (parent) parent.replies.push(comment)
    else roots.push(comment)
  }
  return roots
}

/** Keep records with older status slugs visible until someone moves them to a configured status. */
export function visibleStatuses(statuses: ListStatus[], items: ListItem[]): ListStatus[] {
  const known = new Set(statuses.map(status => status.slug))
  const slugs = [...new Set(items.filter(item => !item.is_folder).map(item => item.status))]
  if (!statuses.length && !slugs.includes('backlog')) slugs.unshift('backlog')
  return [
    ...statuses,
    ...slugs.filter(slug => !known.has(slug)).map((slug, index) => ({
      id: slug,
      slug,
      name: slug.split('_').map(word => word.charAt(0).toUpperCase() + word.slice(1)).join(' '),
      icon: 'ph:circle-dashed',
      color: 'neutral',
      position: (statuses.at(-1)?.position ?? -1) + index + 1,
      is_done: items.some(item => item.status === slug && !!item.completed_at),
      is_default: statuses.length === 0 && slug === 'backlog',
    })),
  ]
}

/** Translate a visual drop index into ordered changes within the moved item's own project. */
export function moveItem(
  all: ListItem[],
  visible: ListItem[],
  id: string,
  status: string,
  index: number,
): Schema['ListItemPositionChanges']['positions'] {
  const moved = visible.find(item => item.id === id)
  if (!moved) return []
  const visibleColumn = visible.filter(item => item.status === status)
  const next = visibleColumn.slice(index).find(item => item.id !== id && item.parent_id === moved.parent_id)
  const previous = visibleColumn.slice(0, index).reverse().find(item => item.id !== id && item.parent_id === moved.parent_id)
  const siblings = all.filter(item => !item.is_folder && item.id !== id && item.status === status && item.parent_id === moved.parent_id)
  const insertAt = next ? siblings.findIndex(item => item.id === next.id) : previous ? siblings.findIndex(item => item.id === previous.id) + 1 : siblings.length
  siblings.splice(insertAt, 0, moved)
  return siblings.flatMap((item, position) => {
    if (item.id === id && status !== item.status) return [{ id, status, position }]
    return item.position === position ? [] : [{ id: item.id, position }]
  })
}
