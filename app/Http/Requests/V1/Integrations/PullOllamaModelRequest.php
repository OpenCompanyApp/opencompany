<?php

namespace App\Http\Requests\V1\Integrations;

use App\Http\Requests\V1\V1Request;

/** Accepts a model identifier for the configured local Ollama daemon. */
class PullOllamaModelRequest extends V1Request
{
    public function rules(): array
    {
        return ['model' => ['required', 'string', 'max:200']];
    }
}
