<?php

namespace App\Http\Resources\V1\Chat;

use App\Http\Resources\V1\V1Resource;
use App\Models\ApprovalRequest;
use Illuminate\Http\Request;

/** The chat card summary. Work owns the approval object and its decision. */
class ApprovalCardResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ApprovalRequest $approval */
        $approval = $this->resource;

        return [
            'id' => (string) $approval->id,
            'type' => $approval->type,
            'title' => $approval->title,
            'description' => $approval->description,
            'requester' => $approval->requester ? new ParticipantResource($approval->requester) : null,
            'amount' => $approval->amount === null ? null : (float) $approval->amount,
            'created_at' => self::timestamp($approval->created_at),
        ];
    }
}
