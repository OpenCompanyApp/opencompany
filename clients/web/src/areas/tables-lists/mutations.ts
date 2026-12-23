import { usePendingTrash } from '@/areas/trash/usePendingTrash'
import { toValue, type MaybeRefOrGetter } from 'vue'
import { useMutation } from '@tanstack/vue-query'
import { intentHeaders, requireData } from '@/api/client'
import { useToast } from '@/composables/useToast'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useRuntime } from '@/session/runtime'
import { listKey, tableKey } from './queries'
import { readRowConflict, RowConflict } from './tables/rowConflict'
import type { DataTableRow, Schema } from './types'

/** Capture the initiating workspace so a late response cannot refresh another tenant. */
function useAreaActions(key: typeof tableKey) {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()
  const toast = useToast()
  const action = useMutation({
    mutationFn: ({ run }: { run: () => Promise<unknown>; queryKey: string[] }) => run(),
    onSuccess: (_, { queryKey }) => queries.invalidateQueries({ queryKey }),
    onError: (error, { queryKey }) => {
      // The table page shows both values of a row conflict.
      if (error instanceof RowConflict) return queries.invalidateQueries({ queryKey })
      toast.error(error.message)
    },
  })

  async function run<T>(operation: (workspace: string) => Promise<T>, segments: string[] = []): Promise<T> {
    const workspace = id.value
    if (!workspace) throw new Error('Select a workspace first.')
    // The operation closure owns its result type. The mutation observer only
    // shares execution, invalidation and error feedback across these actions.
    return await action.mutateAsync({ run: () => operation(workspace), queryKey: key(workspace, ...segments) }) as T
  }

  return { api, run, pending: action.isPending }
}

export function useTableActions(tableId?: MaybeRefOrGetter<string>) {
  const { api, run, pending } = useAreaActions(tableKey)
  const showPendingTrash = usePendingTrash()

  function inTable<T>(operation: (path: { workspace: string; table: string }) => Promise<T>, ...scope: string[]) {
    const table = toValue(tableId)
    if (!table) throw new Error('Select a table first.')
    return run(workspace => operation({ workspace, table }), [table, ...scope])
  }

  return {
    pending,
    createTable: (body: Schema['TableCreate']) => run(async workspace => requireData(await api.POST(
      '/workspaces/{workspace}/tables', { params: { path: { workspace }, header: intentHeaders() }, body },
    ))),
    updateTable: (body: Schema['TableUpdate']) => inTable(async path => requireData(await api.PATCH(
      '/workspaces/{workspace}/tables/{table}', { params: { path }, body },
    ))),
    deleteTable: (table: string) => run(async workspace => {
      const result = await api.DELETE('/workspaces/{workspace}/tables/{table}', {
        params: { path: { workspace, table }, header: intentHeaders() },
      })
      if (result.data) showPendingTrash(result.data, workspace)
      return result
    }),
    duplicateTable: () => {
      const table = toValue(tableId)
      if (!table) throw new Error('Select a table first.')
      return run(async workspace => requireData(await api.POST(
        '/workspaces/{workspace}/tables/{table}/duplicate', { params: { path: { workspace, table }, header: intentHeaders() } },
      )))
    },
    createColumn: (body: Schema['TableColumnCreate']) => inTable(async path => requireData(await api.POST(
      '/workspaces/{workspace}/tables/{table}/columns', { params: { path, header: intentHeaders() }, body },
    )), 'columns'),
    // A column change can also change the rows, and the filters and sorts of the views.
    updateColumn: (column: string, body: Schema['TableColumnUpdate']) => inTable(async path => requireData(await api.PATCH(
      '/workspaces/{workspace}/tables/{table}/columns/{column}', { params: { path: { ...path, column } }, body },
    ))),
    deleteColumn: (column: string) => inTable(path => api.DELETE(
      '/workspaces/{workspace}/tables/{table}/columns/{column}', { params: { path: { ...path, column } } },
    )),
    createView: (body: Schema['TableViewCreate']) => inTable(async path => requireData(await api.POST(
      '/workspaces/{workspace}/tables/{table}/views', { params: { path, header: intentHeaders() }, body },
    )), 'views'),
    updateView: (view: string, body: Schema['TableViewUpdate']) => inTable(async path => requireData(await api.PATCH(
      '/workspaces/{workspace}/tables/{table}/views/{view}', { params: { path: { ...path, view } }, body },
    )), 'views'),
    createRow: (body: Schema['TableRowCreate']) => inTable(async path => requireData(await api.POST(
      '/workspaces/{workspace}/tables/{table}/rows', { params: { path, header: intentHeaders() }, body },
    )), 'rows'),
    /** Rejects with a RowConflict when another person changed a cell of this edit after `version`. */
    updateRow: (row: DataTableRow, version: string, body: Schema['TableRowUpdate']) => run(async workspace => requireData(await api.PATCH(
      '/workspaces/{workspace}/tables/{table}/rows/{row}', {
        params: { path: { workspace, table: row.table_id, row: row.id }, header: { 'If-Match': `"${version}"` } },
        body,
        middleware: [readRowConflict],
      },
    )), [row.table_id, 'rows']),
    deleteRow: (row: string) => inTable(async path => {
      const result = await api.DELETE('/workspaces/{workspace}/tables/{table}/rows/{row}', {
        params: { path: { ...path, row }, header: intentHeaders() },
      })
      if (result.data) showPendingTrash(result.data, path.workspace)
      return result
    }, 'rows'),
    restoreRow: (row: string) => inTable(async path => requireData(await api.POST(
      '/workspaces/{workspace}/tables/{table}/rows/{row}/restore', { params: { path: { ...path, row } } },
    )), 'rows'),
    trashRows: (row_ids: string[]) => inTable(path => api.POST(
      '/workspaces/{workspace}/tables/{table}/rows/bulk-trash', { params: { path }, body: { row_ids } },
    ), 'rows'),
    importRows: (file: File, format: Schema['TableImport']['format']) => inTable(async path => requireData(await api.POST(
      '/workspaces/{workspace}/tables/{table}/import', {
        params: { path, header: intentHeaders() },
        body: { format, file: file.name },
        bodySerializer: () => {
          const form = new FormData()
          form.set('format', format)
          form.set('file', file)
          return form
        },
      },
    )), 'rows'),
    exportTable: (format: Schema['TableExportFormat']['format']) => inTable(async path => {
      // Signed URLs support browser downloads without exposing credentials to the navigation.
      const { url } = requireData(await api.POST(
        '/workspaces/{workspace}/tables/{table}/export/download-url', { params: { path }, body: { format } },
      ))
      const link = document.createElement('a')
      link.href = url
      link.rel = 'noreferrer'
      link.click()
    }),
  }
}

export function useListActions() {
  const { api, run, pending } = useAreaActions(listKey)
  const showPendingTrash = usePendingTrash()

  return {
    pending,
    createItem: (body: Schema['ListItemCreate']) => run(async workspace => requireData(await api.POST(
      '/workspaces/{workspace}/list-items', { params: { path: { workspace }, header: intentHeaders() }, body },
    )), ['items']),
    updateItem: (item: string, body: Schema['ListItemUpdate']) => run(async workspace => requireData(await api.PATCH(
      '/workspaces/{workspace}/list-items/{item}', { params: { path: { workspace, item } }, body },
    )), ['items']),
    deleteItem: (item: string) => run(async workspace => {
      const result = await api.DELETE('/workspaces/{workspace}/list-items/{item}', {
        params: { path: { workspace, item }, header: intentHeaders() },
      })
      if (result.data) showPendingTrash(result.data, workspace)
      return result
    }, ['items']),
    reorderItems: (positions: Schema['ListItemPositionChanges']['positions']) => run(workspace => api.PUT(
      '/workspaces/{workspace}/list-items/order', { params: { path: { workspace } }, body: { positions } },
    ), ['items']),
    addComment: (item: string, body: Schema['ListCommentCreate']) => run(async workspace => requireData(await api.POST(
      '/workspaces/{workspace}/list-items/{item}/comments', { params: { path: { workspace, item }, header: intentHeaders() }, body },
    )), ['comments', item]),
    deleteComment: (item: string, comment: string) => run(workspace => api.DELETE(
      '/workspaces/{workspace}/list-items/{item}/comments/{comment}', { params: { path: { workspace, item, comment } } },
    ), ['comments', item]),
    createStatus: (body: Schema['ListStatusCreate']) => run(async workspace => requireData(await api.POST(
      '/workspaces/{workspace}/list-statuses', { params: { path: { workspace }, header: intentHeaders() }, body },
    ))),
    updateStatus: (status: string, body: Schema['ListStatusUpdate']) => run(async workspace => requireData(await api.PATCH(
      '/workspaces/{workspace}/list-statuses/{status}', { params: { path: { workspace, status } }, body },
    ))),
    deleteStatus: (status: string, replacement_status: string) => run(workspace => api.DELETE(
      '/workspaces/{workspace}/list-statuses/{status}', {
        params: { path: { workspace, status }, query: { replacement_status: replacement_status || undefined } },
      },
    )),
    reorderStatuses: (positions: Schema['PositionChanges']['positions']) => run(workspace => api.PUT(
      '/workspaces/{workspace}/list-statuses/order', { params: { path: { workspace } }, body: { positions } },
    ), ['statuses']),
  }
}
