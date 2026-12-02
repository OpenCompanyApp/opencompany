import type { components } from '@/api/schema'
import type { User } from '@/types'

export type DocumentRecord = components['schemas']['Document']
export type DocumentSummary = components['schemas']['DocumentSummary']
export type DocumentComment = components['schemas']['DocumentComment']
export type DocumentVersion = components['schemas']['DocumentVersion']
export type DocumentAttachment = components['schemas']['DocumentAttachment']
export type DocumentInput = components['schemas']['CreateDocumentInput']
export type DocumentPatch = components['schemas']['UpdateDocumentInput']

/** Presentation data shared by the tree and editor. Only opened documents have content. */
export interface DocumentItem {
  id: string
  title: string
  parentId: string | null
  isFolder: boolean
  isSystem: boolean
  color: string | null
  icon: string | null
  author?: User
  createdAt: string | null
  updatedAt: string | null
  content?: string
  contentFormat?: DocumentRecord['content_format']
}

export function displayAuthor(author: NonNullable<DocumentSummary['author']>): User
export function displayAuthor(author: DocumentSummary['author']): User | undefined
export function displayAuthor(author: DocumentSummary['author']): User | undefined {
  return author ? { id: author.id, name: author.name, type: author.type, avatar: author.avatar_url ?? undefined } : undefined
}

export function toDocumentItem(document: DocumentSummary | DocumentRecord): DocumentItem {
  return {
    id: document.id,
    title: document.title,
    parentId: document.parent_id,
    isFolder: document.is_folder,
    isSystem: document.is_system,
    color: document.color,
    icon: document.icon,
    author: displayAuthor(document.author),
    createdAt: document.created_at,
    updatedAt: document.updated_at,
    ...('content' in document ? { content: document.content, contentFormat: document.content_format } : {}),
  }
}

export interface CommentThread {
  id: string
  content: string
  createdAt: string | null
  author?: User
  resolved: boolean
  resolvedBy?: User
  replies: CommentThread[]
}

/** Assemble the flat API comments after collecting all pages, including cross-page replies. */
export function toCommentThreads(comments: DocumentComment[]): CommentThread[] {
  const ordered = [...comments].sort((a, b) => (a.created_at ?? '').localeCompare(b.created_at ?? '') || a.id.localeCompare(b.id))
  const nodes = new Map(ordered.map(comment => [comment.id, {
    id: comment.id,
    content: comment.content,
    createdAt: comment.created_at,
    author: displayAuthor(comment.author),
    resolved: comment.resolved,
    resolvedBy: displayAuthor(comment.resolved_by),
    replies: [],
  } satisfies CommentThread] as [string, CommentThread]))

  const roots: CommentThread[] = []
  for (const comment of ordered) {
    const node = nodes.get(comment.id)!
    const parent = comment.parent_id ? nodes.get(comment.parent_id) : undefined
    if (parent) parent.replies.push(node)
    else roots.push(node)
  }
  return roots
}
