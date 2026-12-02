<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Gives every backend the same shape for memory and model selection. */
class MemorySettingsResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'memory_embedding_model' => (string) $this->resource['memory_embedding_model'],
            'memory_summary_model' => (string) $this->resource['memory_summary_model'],
            'memory_reranking_model' => (string) $this->resource['memory_reranking_model'],
            'memory_compaction_enabled' => (bool) $this->resource['memory_compaction_enabled'],
            'memory_reranking_enabled' => (bool) $this->resource['memory_reranking_enabled'],
            'model_context_windows' => (object) array_map('intval', (array) $this->resource['model_context_windows']),
        ];
    }
}
