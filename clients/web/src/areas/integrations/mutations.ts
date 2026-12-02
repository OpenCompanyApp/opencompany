import { useMutation } from '@tanstack/vue-query'
import { intentHeaders, requireData } from '@/api/client'
import { agentModelsQuery } from '@/areas/agents-people/queries'
import type { components } from '@/api/schema'
import { useRuntime } from '@/session/runtime'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { integrationKey, providerPath, type ProviderKind } from './queries'

type Schema = components['schemas']
type ProviderTarget = { kind: ProviderKind; provider: string; account?: string }

/** One intent gets one idempotency key and remains bound to its starting workspace. */
export function useIntegrationMutations(workspaceAtSetup?: string) {
  const { api, queries } = useRuntime()
  const { id } = useCurrentWorkspace()

  function action<Input, Output>(run: (workspace: string, input: Input) => Promise<Output>, invalidate: boolean | 'agent-models' = true) {
    const mutation = useMutation({
      // Provider inputs and newly issued keys must not linger in mutation cache.
      gcTime: 0,
      retry: false,
      mutationFn: ({ workspace, input }: { workspace: string; input: Input }) => run(workspace, input),
      async onSuccess(_, { workspace }) {
        if (!invalidate) return
        const refresh = [queries.invalidateQueries({ queryKey: integrationKey(workspace) })]
        if (invalidate === 'agent-models') {
          refresh.push(queries.invalidateQueries({ queryKey: agentModelsQuery(api, workspace).queryKey, exact: true }))
        }
        await Promise.all(refresh)
      },
    })

    return (input: Input) => {
      const workspace = workspaceAtSetup ?? id.value
      if (!workspace) return Promise.reject(new Error('No workspace selected.'))
      return mutation.mutateAsync({ workspace, input }).finally(() => mutation.reset())
    }
  }

  return {
    updateProvider: action(async (workspace, { kind, provider, account, body }: ProviderTarget & { body: Schema['ProviderSettingsInput'] }) =>
      requireData(await api.PATCH(`${providerPath[kind]}/{provider}` as const, {
        params: { path: { workspace, provider }, query: { account } }, body,
      })), 'agent-models'),
    checkProvider: action(async (workspace, { kind, provider, account, body }: ProviderTarget & { body: Schema['ProviderSettingsInput'] }) => {
      await api.POST(`${providerPath[kind]}/{provider}/connection-check` as const, {
        params: { path: { workspace, provider }, query: { account } }, body,
      })
    }, false),
    discoverModels: action(async (workspace, provider: string) => requireData(await api.POST(
      '/workspaces/{workspace}/ai-providers/{provider}/model-discovery', { params: { path: { workspace, provider }, header: intentHeaders() } },
    )), 'agent-models'),
    addAccount: action(async (workspace, { kind, provider, alias }: ProviderTarget & { alias: string }) =>
      requireData(await api.POST(`${providerPath[kind]}/{provider}/accounts` as const, {
        params: { path: { workspace, provider }, header: intentHeaders() }, body: { alias },
      })), 'agent-models'),
    setDefaultAccount: action(async (workspace, { kind, provider, alias }: ProviderTarget & { alias: string }) => {
      await api.PUT(`${providerPath[kind]}/{provider}/accounts/{alias}/default` as const, {
        params: { path: { workspace, provider, alias } },
      })
    }, 'agent-models'),
    createMcp: action(async (workspace, body: Schema['McpServerInput']) => requireData(await api.POST(
      '/workspaces/{workspace}/mcp-servers', { params: { path: { workspace }, header: intentHeaders() }, body },
    ))),
    updateMcp: action(async (workspace, { server, body }: { server: string; body: Schema['McpServerPatch'] }) => requireData(await api.PATCH(
      '/workspaces/{workspace}/mcp-servers/{server}', { params: { path: { workspace, server } }, body },
    ))),
    deleteMcp: action(async (workspace, server: string) => {
      await api.DELETE('/workspaces/{workspace}/mcp-servers/{server}', { params: { path: { workspace, server } } })
    }),
    testMcp: action(async (workspace, { server, body }: { server?: string; body: Schema['McpConnectionOverrides'] }) => {
      if (server) {
        await api.POST('/workspaces/{workspace}/mcp-servers/{server}/connection-check', { params: { path: { workspace, server } }, body })
      } else {
        await api.POST('/workspaces/{workspace}/mcp-servers/connection-check', {
          params: { path: { workspace } }, body: { ...body, url: body.url ?? '' },
        })
      }
    }, false),
    discoverMcp: action(async (workspace, server: string) => requireData(await api.POST(
      '/workspaces/{workspace}/mcp-servers/{server}/tool-discovery', { params: { path: { workspace, server }, header: intentHeaders() } },
    ))),
    updateGateway: action(async (workspace, body: Schema['GatewaySettings']) => requireData(await api.PUT(
      '/workspaces/{workspace}/ai-gateway/settings', { params: { path: { workspace } }, body },
    ))),
    issueKey: action(async (workspace, body: Schema['IssueGatewayKeyInput']) => requireData(await api.POST(
      '/workspaces/{workspace}/ai-gateway/keys', { params: { path: { workspace }, header: intentHeaders() }, body },
    ))),
    revokeKey: action(async (workspace, key: string) => {
      await api.DELETE('/workspaces/{workspace}/ai-gateway/keys/{key}', { params: { path: { workspace, key } } })
    }),
    startCodex: action(async (workspace, _: void) => requireData(await api.POST(
      '/workspaces/{workspace}/installation/codex/device-attempts', { params: { path: { workspace }, header: intentHeaders() } },
    )), false),
    pollCodex: action(async (workspace, attempt: string) => requireData(await api.POST(
      '/workspaces/{workspace}/installation/codex/device-attempts/{attempt}/poll', { params: { path: { workspace, attempt } } },
    )), 'agent-models'),
    checkCodex: action(async (workspace, _: void) => {
      await api.POST('/workspaces/{workspace}/installation/codex/connection-check', { params: { path: { workspace } } })
    }, false),
    disconnectCodex: action(async (workspace, _: void) => {
      await api.DELETE('/workspaces/{workspace}/installation/codex/connection', { params: { path: { workspace } } })
    }, 'agent-models'),
    telegramProfile: action(async (workspace, command: 'health-check' | 'profile-sync' | 'webhook' | 'webhook/secret-rotation') => {
      const params = { path: { workspace } }
      if (command === 'health-check') return requireData(await api.POST('/workspaces/{workspace}/telegram/health-check', { params }))
      const keyed = { ...params, header: intentHeaders() }
      if (command === 'webhook') return requireData(await api.PUT('/workspaces/{workspace}/telegram/webhook', { params: keyed }))
      return requireData(await api.POST(`/workspaces/{workspace}/telegram/${command}` as const, { params: keyed }))
    }),
    testTelegram: action(async (workspace, _: void) => requireData(await api.POST(
      '/workspaces/{workspace}/telegram/test-deliveries', { params: { path: { workspace }, header: intentHeaders() } },
    ))),
    repairTelegram: action(async (workspace, body: Schema['TelegramRepairInput']) => requireData(await api.POST(
      '/workspaces/{workspace}/telegram/repairs', { params: { path: { workspace }, header: intentHeaders() }, body },
    ))),
    retryTelegram: action(async (workspace, delivery: string) => {
      await api.POST('/workspaces/{workspace}/telegram/deliveries/{delivery}/retry', { params: { path: { workspace, delivery }, header: intentHeaders() } })
    }),
    replayTelegram: action(async (workspace, receipt: string) => {
      await api.POST('/workspaces/{workspace}/telegram/receipts/{receipt}/replay', { params: { path: { workspace, receipt }, header: intentHeaders() } })
    }),
    updateMemory: action(async (workspace, body: Schema['MemoryModelSettingsPatch']) => requireData(await api.PATCH(
      '/workspaces/{workspace}/memory/settings', { params: { path: { workspace } }, body },
    ))),
    pullOllama: action(async (workspace, { model, signal }: { model: string; signal: AbortSignal }) => {
      const result = await api.POST('/workspaces/{workspace}/ollama/model-pulls', {
        params: { path: { workspace } }, body: { model }, parseAs: 'stream', signal,
      })
      const stream = requireData(result)
      if (!stream) throw new Error('Ollama did not return a progress stream.')
      return stream
    }, false),
  }
}
