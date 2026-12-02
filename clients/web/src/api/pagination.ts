type CursorMeta = { meta: { next_cursor: string | null } }
type CursorPage<T> = CursorMeta & { data: T[] }

/**
 * Collect a complete snapshot for consumers such as trees and pickers.
 * Loaders pass the query's signal to the transport. Check it at page
 * boundaries too, so a cancelled traversal cannot publish a stale snapshot.
 */
export async function collectPages<T>(
  signal: AbortSignal,
  load: (cursor: string | undefined) => Promise<CursorPage<T>>,
): Promise<T[]> {
  const items: T[] = []
  const seen = new Set<string>()
  let cursor: string | undefined
  do {
    signal.throwIfAborted()
    const page = await load(cursor)
    signal.throwIfAborted()
    items.push(...page.data)
    cursor = page.meta.next_cursor ?? undefined
    if (cursor !== undefined) {
      if (seen.has(cursor)) throw new Error('The server returned a repeated cursor.')
      seen.add(cursor)
    }
  } while (cursor !== undefined)
  return items
}

/** Stop infinite queries before requesting a page already cached for this traversal. */
export function nextPageCursor(
  page: CursorMeta,
  _pages: readonly unknown[],
  _cursor: string | undefined,
  loadedCursors: readonly (string | undefined)[],
): string | undefined {
  const next = page.meta.next_cursor
  return next === null || loadedCursors.includes(next) ? undefined : next
}
