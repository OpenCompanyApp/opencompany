import type { components } from '@/api/schema'
import type { User } from '@/types'

export type Schema = components['schemas']

export type DataTable = Schema['Table']
export type DataTableColumn = Schema['TableColumn']
export type DataTableRow = Schema['TableRow']
export type DataTableView = Schema['TableView']
export type RowSort = Schema['TableRowSort']
export type DataTableViewType = DataTableView['type']
export type DataTableViewConfig = NonNullable<DataTableView['config']>
export type Priority = Schema['ListItem']['priority']
export type ListItemStatus = Schema['ListItem']['status']
export type ListStatus = Schema['ListStatus']

/** Resolve the same minimal person projection for cards, detail and comments. */
export type ListItem = Schema['ListItem'] & {
  assignee?: User
  collaborators: User[]
}

export type ListComment = Schema['ListComment'] & {
  author?: User
  replies: ListComment[]
}

/** Shared avatar components use presentation props derived from API assignees. */
export function presentAssignee(person: Schema['ListAssignee']): User {
  return {
    id: person.id,
    name: person.name,
    type: person.type,
    avatar: person.avatar_url ?? undefined,
    agentType: person.agent_type ?? undefined,
    status: person.status ?? undefined,
  }
}
