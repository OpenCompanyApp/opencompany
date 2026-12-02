import type { components, paths } from '@/api/schema'

export type Settings = components['schemas']['WorkspaceSettings']
export type SettingsPatch = components['schemas']['WorkspaceSettingsPatch']
export type ActionPolicy = components['schemas']['WorkspaceActionPolicy']
export type WebSettingsData = Settings['web']
export type WorkspaceDisk = components['schemas']['WorkspaceStorageDisk']
export type DiskConfigPatch = components['schemas']['StorageDiskOptions']
export type DiskPatch = components['schemas']['UpdateStorageDiskInput']
export type CreateDisk = components['schemas']['CreateStorageDiskInput']
export type SettingsCommand = paths['/workspaces/{workspace}/settings/commands/{command}']['post']['parameters']['path']['command']
