<?php

namespace App\Http\Resources\V1\Chat;

use App\Domain\Authorization\Application\ApprovalResolutionPolicy;
use App\Http\Resources\V1\V1Resource;
use App\Http\Resources\V1\Work\ApprovalProgress;
use App\Models\ApprovalRequest;
use Illuminate\Http\Request;

/** The chat card summary. Work owns the approval object and its decision. */
class ApprovalCardResource extends V1Resource
{
    use ApprovalProgress;

    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ApprovalRequest $approval */
        $approval = $this->resource;

        return [
            ...$this->approvalProgress($approval),
            'status' => $approval->effectiveStatus(),
            'can_resolve' => $approval->effectiveStatus() === 'pending'
                && app(ApprovalResolutionPolicy::class)->canResolve($approval, $request->user()),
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
