<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\Channel;
use Illuminate\Http\Request;

/** Versioned listchannel representation for the workspace lists contract. */
final class ListChannelResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Channel $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'name' => $record->name,
            'type' => $record->type,
        ];
    }
}
