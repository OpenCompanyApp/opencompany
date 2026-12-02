<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;
use Illuminate\Support\Carbon;

/** A single event projected from workspace work records. */
class ActivityResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $row = $this->resource;

        return [
            'id' => $row->id,
            'type' => $row->type,
            'description' => $row->description,
            'actor_id' => $row->actor_id,
            'actor' => $row->actor ? new WorkActorResource($row->actor) : null,
            'occurred_at' => self::timestamp(Carbon::parse($row->occurred_at)),
            'subject' => ['type' => $row->subject_type, 'id' => $row->subject_id, 'label' => $row->label],
            'amount' => $row->amount === null ? null : (float) $row->amount,
        ];
    }
}
