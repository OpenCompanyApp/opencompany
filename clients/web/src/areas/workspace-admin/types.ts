import type { components, paths } from '@/api/schema'

export type Settings = components['schemas']['WorkspaceSettings']
export type SettingsPatch = components['schemas']['WorkspaceSettingsPatch']
export type ActionPolicy = components['schemas']['WorkspaceActionPolicy']
export type WebSettingsData = Settings['web']
export type WorkspaceDisk = components['schemas']['WorkspaceDisk']
export type DiskConfigPatch = components['schemas']['WorkspaceDiskConfigPatch']
export type DiskPatch = components['schemas']['UpdateWorkspaceDisk']
export type CreateDisk = components['schemas']['CreateWorkspaceDisk']
export type SettingsCommand = paths['/workspaces/{workspace}/settings/commands/{command}']['post']['parameters']['path']['command']
