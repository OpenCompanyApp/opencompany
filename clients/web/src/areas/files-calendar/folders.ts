import type { FolderTreeNode, WorkspaceFile } from './types'

/** Assemble the sidebar from paginated metadata without assuming parent-before-child order. */
export function folderTree(folders: WorkspaceFile[]): FolderTreeNode[] {
  const index = new Map(folders.map(file => [file.id, { id: file.id, name: file.name, children: [] } as FolderTreeNode]))
  const roots: FolderTreeNode[] = []
  for (const file of [...folders].sort((a, b) => a.name.localeCompare(b.name))) {
    const node = index.get(file.id)!
    const parent = file.folder_id ? index.get(file.folder_id) : undefined
    ;(parent?.children ?? roots).push(node)
  }
  return roots
}

export function folderPath(nodes: FolderTreeNode[], id: string | null): { id: string; name: string }[] {
  if (id === null) return []
  for (const node of nodes) {
    if (node.id === id) return [{ id: node.id, name: node.name }]
    const children = folderPath(node.children, id)
    if (children.length) return [{ id: node.id, name: node.name }, ...children]
  }
  return []
}
