import { ref, reactive, computed, watch, onScopeDispose } from 'vue'
import type { Ref } from 'vue'
import type { components } from '@/api/schema'
import { useCurrentWorkspace } from '@/session/useCurrentWorkspace'
import { useIntegrationQueries } from './queries'
import { useIntegrationMutations } from './mutations'
import { readOllamaPull } from './ollamaStream'

type Schema = components['schemas']
type MemorySettingsData = Schema['MemoryModelSettings']
type Model = Schema['MemoryModel'] & { providerName: string }
type ProviderInfo = Schema['MemorySummaryProvider']
type ProviderGroup = { provider: string; providerName: string; configured: boolean; models: Model[] }

// Only the first colon separates the provider from the model. Ollama IDs can include a tag.
function parseModel(value: string) {
  const separator = value.indexOf(':')
  return separator === -1 ? [value, ''] : [value.slice(0, separator), value.slice(separator + 1)]
}

export function useMemorySettings(initialMemory: MemorySettingsData) {
  const queries = useIntegrationQueries()
  const mutations = useIntegrationMutations(useCurrentWorkspace().id.value)
  const error = ref('')
  const saving = ref(false)
  const saved = ref(false)
  let download: AbortController | undefined
  let saveTimer: ReturnType<typeof setTimeout> | undefined
  let disposed = false

  onScopeDispose(() => {
    disposed = true
    download?.abort()
    if (saveTimer) clearTimeout(saveTimer)
    void saveMemory()
  })

  // --- Core settings state ---
  const memorySettings = reactive<MemorySettingsData>({ ...initialMemory })

  const newOverrideModel = ref('')
  const newOverrideTokens = ref<number | undefined>(undefined)

  // --- Summary model ---
  const allProviders = ref<ProviderInfo[]>([])
  const loadingProviders = ref(false)
  const selectedSummaryProvider = ref('')
  const selectedSummaryModel = ref('')

  function parseSummaryModel(value: string) {
    const parts = parseModel(value)
    selectedSummaryProvider.value = parts[0] || ''
    selectedSummaryModel.value = parts[1] || ''
  }

  const availableSummaryModels = computed(() => {
    const provider = allProviders.value.find(p => p.id === selectedSummaryProvider.value)
    return provider?.models ?? []
  })

  const selectedProviderConfigured = computed(() => {
    const provider = allProviders.value.find(p => p.id === selectedSummaryProvider.value)
    return provider?.configured ?? false
  })

  function onSummaryProviderChange() {
    const models = availableSummaryModels.value
    selectedSummaryModel.value = models.length > 0 ? models[0].id : ''
    syncSummaryModel()
  }

  function syncSummaryModel() {
    if (selectedSummaryProvider.value && selectedSummaryModel.value) {
      memorySettings.memory_summary_model = `${selectedSummaryProvider.value}:${selectedSummaryModel.value}`
    }
  }

  // --- Embedding model ---
  const embeddingModelOptions = ref<Model[]>([])
  const loadingEmbeddingModels = ref(false)
  const embeddingSource = ref<'self-hosted' | 'cloud'>('self-hosted')
  const selectedOllamaModel = ref('')
  const selectedCloudProvider = ref('')
  const selectedCloudModel = ref('')
  const expandedOllamaModel = ref<string | null>(null)
  const pullingModel = ref<string | null>(null)
  const pullProgress = ref<{ percent: number; status: string } | null>(null)

  function parseEmbeddingModel(value: string) {
    const [provider, model] = parseModel(value)
    if (provider === 'ollama') {
      embeddingSource.value = 'self-hosted'
      selectedOllamaModel.value = model || ''
    } else {
      embeddingSource.value = 'cloud'
      selectedCloudProvider.value = provider || ''
      selectedCloudModel.value = model || ''
    }
  }

  function syncEmbeddingModel() {
    if (embeddingSource.value === 'self-hosted' && selectedOllamaModel.value) {
      memorySettings.memory_embedding_model = `ollama:${selectedOllamaModel.value}`
    } else if (embeddingSource.value === 'cloud' && selectedCloudProvider.value && selectedCloudModel.value) {
      memorySettings.memory_embedding_model = `${selectedCloudProvider.value}:${selectedCloudModel.value}`
    }
  }

  const ollamaModels = computed(() =>
    embeddingModelOptions.value.filter(m => m.provider === 'ollama')
  )

  function toggleOllamaModelExpand(modelId: string) {
    expandedOllamaModel.value = expandedOllamaModel.value === modelId ? null : modelId
  }

  const cloudProviders = computed<(ProviderGroup & { type: 'cloud' | 'local' | 'llm' })[]>(() => {
    const groups = new Map<string, ProviderGroup & { type: 'cloud' | 'local' | 'llm' }>()
    for (const model of embeddingModelOptions.value) {
      if (model.provider === 'ollama') continue
      if (!groups.has(model.provider)) {
        groups.set(model.provider, {
          provider: model.provider,
          providerName: model.providerName,
          configured: model.configured ?? false,
          type: model.type,
          models: [],
        })
      }
      groups.get(model.provider)!.models.push(model)
    }
    return Array.from(groups.values())
  })

  const availableCloudModels = computed(() =>
    embeddingModelOptions.value.filter(m => m.provider === selectedCloudProvider.value)
  )

  const selectedCloudProviderInfo = computed(() =>
    cloudProviders.value.find(g => g.provider === selectedCloudProvider.value)
  )

  function selectOllamaModel(modelId: string) {
    embeddingSource.value = 'self-hosted'
    selectedOllamaModel.value = modelId
    syncEmbeddingModel()
  }

  function onCloudProviderChange() {
    embeddingSource.value = 'cloud'
    selectedOllamaModel.value = ''
    const models = availableCloudModels.value
    selectedCloudModel.value = models[0]?.model ?? ''
    syncEmbeddingModel()
  }

  function onCloudModelChange() {
    embeddingSource.value = 'cloud'
    selectedOllamaModel.value = ''
    syncEmbeddingModel()
  }

  // --- Ollama status ---
  const ollamaStatus = ref<Schema['OllamaStatus']>({ online: false, models: [] })

  async function checkOllamaStatus() {
    try {
      ollamaStatus.value = await queries.ollama()
    } catch {
      ollamaStatus.value = { online: false, models: [] }
    }
  }

  async function pull(
    model: string,
    active: Ref<string | null>,
    progress: Ref<{ percent: number; status: string } | null>,
    kind: 'embedding' | 'reranking',
    select: (model: string) => void,
  ) {
    if (download) return
    const controller = new AbortController()
    download = controller
    active.value = model
    progress.value = { percent: 0, status: 'starting' }
    error.value = ''
    try {
      const stream = await mutations.pullOllama({ model, signal: controller.signal })
      await readOllamaPull(stream, value => { progress.value = value })
      if (disposed) return
      await Promise.all([refreshModels(kind), checkOllamaStatus()])
      if (!disposed) select(model)
    } catch (reason) {
      if (!disposed) error.value = reason instanceof Error ? reason.message : 'Could not download the model.'
    } finally {
      download = undefined
      active.value = null
      progress.value = null
    }
  }

  function pullOllamaModel(model: string) {
    return pull(model, pullingModel, pullProgress, 'embedding', selectOllamaModel)
  }

  async function refreshModels(kind: 'embedding' | 'reranking') {
    const values = (await queries.memoryModels(kind)).map(model => ({ ...model, providerName: model.provider_name }))
    if (kind === 'embedding') embeddingModelOptions.value = values
    else rerankingModelOptions.value = values
  }

  // --- Reranking model ---
  const rerankingModelOptions = ref<Model[]>([])
  const loadingRerankingModels = ref(false)
  const rerankingSource = ref<'self-hosted' | 'cloud' | 'llm'>('self-hosted')
  const selectedOllamaRerankModel = ref('')
  const selectedRerankCloudProvider = ref('')
  const selectedRerankCloudModel = ref('')
  const selectedRerankLlmProvider = ref('')
  const selectedRerankLlmModel = ref('')
  const expandedOllamaRerankModel = ref<string | null>(null)
  const pullingRerankModel = ref<string | null>(null)
  const pullRerankProgress = ref<{ percent: number; status: string } | null>(null)

  function toggleOllamaRerankModelExpand(modelId: string) {
    expandedOllamaRerankModel.value = expandedOllamaRerankModel.value === modelId ? null : modelId
  }

  function parseRerankingModel(value: string) {
    const [provider, model] = parseModel(value)
    if (provider === 'ollama') {
      rerankingSource.value = 'self-hosted'
      selectedOllamaRerankModel.value = model || ''
    } else if (provider === 'cohere' || provider === 'jina') {
      rerankingSource.value = 'cloud'
      selectedRerankCloudProvider.value = provider || ''
      selectedRerankCloudModel.value = model || ''
    } else {
      rerankingSource.value = 'llm'
      selectedRerankLlmProvider.value = provider || ''
      selectedRerankLlmModel.value = model || ''
    }
  }

  function syncRerankingModel() {
    if (rerankingSource.value === 'self-hosted' && selectedOllamaRerankModel.value) {
      memorySettings.memory_reranking_model = `ollama:${selectedOllamaRerankModel.value}`
    } else if (rerankingSource.value === 'cloud' && selectedRerankCloudProvider.value && selectedRerankCloudModel.value) {
      memorySettings.memory_reranking_model = `${selectedRerankCloudProvider.value}:${selectedRerankCloudModel.value}`
    } else if (rerankingSource.value === 'llm' && selectedRerankLlmProvider.value && selectedRerankLlmModel.value) {
      memorySettings.memory_reranking_model = `${selectedRerankLlmProvider.value}:${selectedRerankLlmModel.value}`
    }
  }

  function selectOllamaRerankModel(modelId: string) {
    rerankingSource.value = 'self-hosted'
    selectedOllamaRerankModel.value = modelId
    syncRerankingModel()
  }

  const ollamaRerankModels = computed(() =>
    rerankingModelOptions.value.filter(m => m.provider === 'ollama')
  )

  const rerankCloudProviders = computed<ProviderGroup[]>(() => {
    const groups = new Map<string, ProviderGroup>()
    for (const model of rerankingModelOptions.value) {
      if (model.type !== 'cloud') continue
      if (!groups.has(model.provider)) {
        groups.set(model.provider, {
          provider: model.provider,
          providerName: model.providerName,
          configured: model.configured ?? false,
          models: [],
        })
      }
      groups.get(model.provider)!.models.push(model)
    }
    return Array.from(groups.values())
  })

  const availableRerankCloudModels = computed(() =>
    rerankingModelOptions.value.filter(m => m.provider === selectedRerankCloudProvider.value && m.type === 'cloud')
  )

  const selectedRerankCloudProviderInfo = computed(() =>
    rerankCloudProviders.value.find(g => g.provider === selectedRerankCloudProvider.value)
  )

  function onRerankCloudProviderChange() {
    rerankingSource.value = 'cloud'
    selectedOllamaRerankModel.value = ''
    const models = availableRerankCloudModels.value
    selectedRerankCloudModel.value = models[0]?.model ?? ''
    syncRerankingModel()
  }

  function onRerankCloudModelChange() {
    rerankingSource.value = 'cloud'
    selectedOllamaRerankModel.value = ''
    syncRerankingModel()
  }

  const rerankLlmProviders = computed<ProviderGroup[]>(() => {
    const groups = new Map<string, ProviderGroup>()
    for (const model of rerankingModelOptions.value) {
      if (model.type !== 'llm') continue
      if (!groups.has(model.provider)) {
        groups.set(model.provider, {
          provider: model.provider,
          providerName: model.providerName,
          configured: model.configured ?? false,
          models: [],
        })
      }
      groups.get(model.provider)!.models.push(model)
    }
    return Array.from(groups.values())
  })

  const availableRerankLlmModels = computed(() =>
    rerankingModelOptions.value.filter(m => m.provider === selectedRerankLlmProvider.value && m.type === 'llm')
  )

  const selectedRerankLlmProviderInfo = computed(() =>
    rerankLlmProviders.value.find(g => g.provider === selectedRerankLlmProvider.value)
  )

  function onRerankLlmProviderChange() {
    rerankingSource.value = 'llm'
    selectedOllamaRerankModel.value = ''
    selectedRerankCloudProvider.value = ''
    selectedRerankCloudModel.value = ''
    const models = availableRerankLlmModels.value
    selectedRerankLlmModel.value = models[0]?.model ?? ''
    syncRerankingModel()
  }

  function onRerankLlmModelChange() {
    rerankingSource.value = 'llm'
    selectedOllamaRerankModel.value = ''
    selectedRerankCloudProvider.value = ''
    selectedRerankCloudModel.value = ''
    syncRerankingModel()
  }

  function pullOllamaRerankModel(model: string) {
    return pull(model, pullingRerankModel, pullRerankProgress, 'reranking', selectOllamaRerankModel)
  }

  // --- Context window overrides ---
  function addOverride() {
    if (!newOverrideModel.value || !newOverrideTokens.value) return
    memorySettings.model_context_windows = {
      ...memorySettings.model_context_windows,
      [newOverrideModel.value]: newOverrideTokens.value,
    }
    newOverrideModel.value = ''
    newOverrideTokens.value = undefined
  }

  function deleteOverride(model: string) {
    const { [model]: _, ...rest } = memorySettings.model_context_windows
    memorySettings.model_context_windows = rest
  }

  // --- Auto-save ---
  let memoryInitialized = false

  // Serialize writes so a slow request cannot overwrite more recent edits.
  let dirty = false
  async function saveMemory() {
    if (saving.value || !dirty) return
    dirty = false
    saving.value = true
    saved.value = false
    error.value = ''
    try {
      await mutations.updateMemory({ ...memorySettings, model_context_windows: { ...memorySettings.model_context_windows } })
      saved.value = true
    } catch (reason) {
      error.value = reason instanceof Error ? reason.message : 'Could not save memory settings.'
    } finally {
      saving.value = false
      if (dirty) void saveMemory()
    }
  }
  watch(memorySettings, () => {
    if (!memoryInitialized) return
    dirty = true
    if (saveTimer) clearTimeout(saveTimer)
    saveTimer = setTimeout(saveMemory, 600)
  }, { deep: true })

  // --- Initialization ---
  function initialize() {
    parseSummaryModel(memorySettings.memory_summary_model)
    parseEmbeddingModel(memorySettings.memory_embedding_model)
    parseRerankingModel(memorySettings.memory_reranking_model)
    memoryInitialized = true
  }

  async function loadModelOptions() {
    loadingProviders.value = true
    loadingEmbeddingModels.value = true
    loadingRerankingModels.value = true

    const results = await Promise.allSettled([
      queries.memorySummaryProviders().then(providers => { allProviders.value = providers })
        .finally(() => { loadingProviders.value = false }),
      refreshModels('embedding').finally(() => { loadingEmbeddingModels.value = false }),
      refreshModels('reranking').finally(() => { loadingRerankingModels.value = false }),
      checkOllamaStatus(),
    ])
    if (results.some(result => result.status === 'rejected')) error.value = 'Some model choices could not be loaded.'
  }

  return {
    // Core state
    memorySettings,
    error,
    saving,
    saved,
    newOverrideModel,
    newOverrideTokens,

    // Summary model
    allProviders,
    loadingProviders,
    selectedSummaryProvider,
    selectedSummaryModel,
    availableSummaryModels,
    selectedProviderConfigured,
    onSummaryProviderChange,
    syncSummaryModel,

    // Embedding model
    embeddingModelOptions,
    loadingEmbeddingModels,
    embeddingSource,
    selectedOllamaModel,
    selectedCloudProvider,
    selectedCloudModel,
    expandedOllamaModel,
    pullingModel,
    pullProgress,
    ollamaModels,
    cloudProviders,
    availableCloudModels,
    selectedCloudProviderInfo,
    toggleOllamaModelExpand,
    selectOllamaModel,
    onCloudProviderChange,
    onCloudModelChange,
    pullOllamaModel,

    // Ollama status
    ollamaStatus,
    checkOllamaStatus,

    // Reranking model
    rerankingModelOptions,
    loadingRerankingModels,
    rerankingSource,
    selectedOllamaRerankModel,
    selectedRerankCloudProvider,
    selectedRerankCloudModel,
    selectedRerankLlmProvider,
    selectedRerankLlmModel,
    expandedOllamaRerankModel,
    pullingRerankModel,
    pullRerankProgress,
    ollamaRerankModels,
    rerankCloudProviders,
    availableRerankCloudModels,
    selectedRerankCloudProviderInfo,
    rerankLlmProviders,
    availableRerankLlmModels,
    selectedRerankLlmProviderInfo,
    toggleOllamaRerankModelExpand,
    selectOllamaRerankModel,
    onRerankCloudProviderChange,
    onRerankCloudModelChange,
    onRerankLlmProviderChange,
    onRerankLlmModelChange,
    pullOllamaRerankModel,

    // Context window overrides
    addOverride,
    deleteOverride,

    // Initialization
    initialize,
    loadModelOptions,
  }
}
