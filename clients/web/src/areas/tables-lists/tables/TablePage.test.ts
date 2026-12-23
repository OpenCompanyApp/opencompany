import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import { flushPromises, mount } from '@vue/test-utils'
import { createMemoryHistory, createRouter } from 'vue-router'
import { expect, it } from 'vitest'
import { createApiClient } from '@/api/client'
import { RuntimeKey } from '@/session/runtime'
import type { DataTableColumn, DataTableRow, DataTableView, RowSort } from '../types'
import TableGrid from './TableGrid.vue'
import TablePage from './TablePage.vue'

const column: DataTableColumn = { id: 'amount', table_id: 'deals', name: 'Amount', type: 'number', order: 0, required: false, options: null }
const row: DataTableRow = {
  id: 'one', table_id: 'deals', version: 'v1', data: { amount: 5 }, created_at: null, updated_at: null, deleted_at: null, created_by: null,
}
const viewSort: RowSort = { column_id: 'amount', direction: 'desc' }
const view: DataTableView = {
  id: 'won', table_id: 'deals', name: 'Won', type: 'grid', hidden_columns: null, filters: null, sorts: [viewSort], config: null,
}

/** Open the table and record the parameters of each request for a page of rows. */
async function open(answer: (query: URLSearchParams) => Response) {
  const pages: Record<string, string>[] = []
  const list = (data: unknown[]) => Response.json({ data, meta: { next_cursor: null, prev_cursor: null, has_more: false } })
  const api = createApiClient({ fetch: async (request) => {
    const url = new URL(request.url)
    const path = url.pathname.split('/tables/deals')[1]
    switch (path) {
      case undefined: return Response.json({ user: { id: 'me', name: 'Me' }, memberships: [{ role: 'member', workspace: { id: 'one', slug: 'one', name: 'One' } }] })
      case '': return Response.json({ id: 'deals', name: 'Deals', description: null, icon: null, created_by: null, created_at: null, updated_at: null })
      case '/columns': return list([column])
      case '/views': return list([view])
      case '/rows/count': return Response.json({ count: 120 })
    }
    pages.push(Object.fromEntries(url.searchParams))
    return answer(url.searchParams)
  } })
  const queries = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/:ws/tables', name: 'tables', component: TablePage },
      { path: '/:ws/tables/:tableId', name: 'table', component: TablePage },
    ],
  })
  await router.push('/one/tables/deals')
  const wrapper = mount(TablePage, {
    props: { tableId: 'deals' },
    global: {
      plugins: [router, [VueQueryPlugin, { queryClient: queries }]],
      provide: { [RuntimeKey as symbol]: { api, queries } },
      stubs: { TableHeader: true, DropdownMenu: true, ConfirmDialog: true, Icon: true },
    },
  })
  const settle = async () => { for (let turn = 0; turn < 5; turn++) await flushPromises() }
  await settle()
  const nextPage = async () => {
    await wrapper.findAll('button').find(button => button.text() === 'Next')!.trigger('click')
    await settle()
  }
  return { wrapper, pages, settle, nextPage }
}

const firstPage = () => Response.json({ data: [row], meta: { next_cursor: 'second', prev_cursor: null, has_more: true } })

it('leaves the filter, the sort and the count to the server', async () => {
  const { wrapper, pages, settle, nextPage } = await open(firstPage)
  expect(pages.at(-1)).toEqual({ state: 'live', view: 'won', limit: '50' })
  expect(wrapper.getComponent(TableGrid).props('sort')).toEqual(viewSort)
  expect(wrapper.text()).toContain('120 rows')

  // A new order starts from the first page.
  await nextPage()
  expect(pages.at(-1)).toMatchObject({ view: 'won', cursor: 'second' })
  const sort: RowSort = { column_id: 'amount', direction: 'asc' }
  wrapper.getComponent(TableGrid).vm.$emit('update:sort', sort)
  await settle()
  expect(pages.at(-1)).toEqual({ state: 'live', view: 'won', sort: JSON.stringify([sort]), limit: '50' })
  expect(wrapper.getComponent(TableGrid).props('sort')).toEqual(sort)
})

it('starts again when the view changed and its cursor ended', async () => {
  const { wrapper, pages, nextPage } = await open(query => query.has('cursor')
    ? Response.json({ message: 'Invalid.', code: 'validation_failed', errors: { cursor: ['Start again.'] } }, { status: 422 })
    : firstPage())
  await nextPage()
  expect(pages.at(-1)).not.toHaveProperty('cursor')
  expect(wrapper.getComponent(TableGrid).props('rows')).toEqual([row])
})
