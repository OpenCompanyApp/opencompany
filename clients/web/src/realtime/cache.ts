import type { QueryClient, QueryKey } from '@tanstack/vue-query'

/** Invalidate all detail and list queries beneath a resource's workspace key. */
export function invalidateResource(queries: QueryClient, queryKey: QueryKey) {
    return queries.invalidateQueries({ queryKey })
}

/** Patch a fully loaded collection, preserving the original snapshot if the record is absent. */
export function patchRecord<T extends { id: string }>(queries: QueryClient, queryKey: QueryKey, id: string, fields: Partial<T>) {
    return queries.setQueryData<T[]>(queryKey, items => {
        if (!items?.some(item => item.id === id)) return items
        return items.map(item => item.id === id ? { ...item, ...fields } : item)
    })
}
