<?php

namespace App\Http\Resources\V1\Integrations;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Runtime availability and downloaded model names, without the private URL. */
class OllamaStatusResource extends V1Resource
{
    public function toArray(Request $request): array
    {
        return [
            'online' => $this->resource['online'],
            'models' => $this->resource['models'],
        ];
    }
}
