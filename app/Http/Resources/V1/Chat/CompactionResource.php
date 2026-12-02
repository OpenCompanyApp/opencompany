<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Results of one channel memory compaction command. */
class CompactionResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return ['results' => $this->resource];
    }
}
