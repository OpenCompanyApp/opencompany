<?php

namespace App\Http\Requests\V1\Integrations;

use App\Http\Requests\V1\V1Request;

/** Updates workspace model assignments and their context-window overrides. */
class MemorySettingsRequest extends V1Request
{
    public function rules(): array
    {
        $model = ['sometimes', 'required', 'string', 'max:255'];

        return [
            'memory_embedding_model' => $model,
            'memory_summary_model' => $model,
            'memory_reranking_model' => $model,
            'memory_compaction_enabled' => ['sometimes', 'required', 'boolean'],
            'memory_reranking_enabled' => ['sometimes', 'required', 'boolean'],
            'model_context_windows' => ['sometimes', 'array', 'max:250'],
            'model_context_windows.*' => ['required', 'integer', 'min:1'],
        ];
    }
}
