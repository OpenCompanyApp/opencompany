import type { components } from '@/api/schema'

type Schemas = components['schemas']

export type WorkspaceFile = Schemas['WorkspaceFile']
export type WorkspaceDisk = Schemas['WorkspaceStorageDisk']
export type CalendarEvent = Schemas['CalendarEvent']
export type CalendarFeed = Schemas['CalendarSubscription']
export type CalendarEventInput = Schemas['CreateCalendarEventInput']
export type FolderTreeNode = { id: string; name: string; children: FolderTreeNode[] }
