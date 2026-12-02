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
        /** @var object{id: string, runtime: ?string, source_digest: string, engine_digest: ?string, status: string, created_at: string, source?: string} $row */
        $row = $this->resource;

        return [
            'id' => (string) $row->id,
            'runtime' => $row->runtime,
            'source_digest' => $row->source_digest,
            'engine_digest' => $row->engine_digest,
            'status' => $row->status,
            'created_at' => self::timestamp(Carbon::parse($row->created_at)),
            ...(isset($row->source) ? ['source' => $row->source] : []),
        ];
    }
}
