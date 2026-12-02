<?php

namespace App\Http\Resources\V1\RoutinesDev;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;
use Illuminate\Support\Carbon;

/** Immutable source history. The detail projection adds source to the list metadata. */
final class ScriptRevisionResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => (string) $this->id,
            'runtime' => $this->runtime,
            'source_digest' => $this->source_digest,
            'engine_digest' => $this->engine_digest,
            'status' => $this->status,
            'created_at' => self::timestamp(Carbon::parse($this->created_at)),
            ...(isset($this->resource->source) ? ['source' => $this->source] : []),
        ];
    }
}
