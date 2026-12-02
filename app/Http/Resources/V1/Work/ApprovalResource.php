<?php

namespace App\Http\Resources\V1\Work;

use App\Domain\Authorization\Application\ApprovalResolutionPolicy;
use App\Domain\Vfs\OpenCompany\Approvals\VfsSecretRedactor;
use App\Http\Resources\V1\V1Resource;
use App\Models\ApprovalRequest;
use Illuminate\Http\Request;

/** Exposes an approval and its redacted scope preview without its executable context. */
class ApprovalResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ApprovalRequest $approval */
        $approval = $this->resource;
        $presentation = $approval->toArray();

        return [
            'id' => $approval->id,
            'type' => $approval->type,
            'status' => $approval->status,
            'title' => $presentation['title'],
            'description' => $presentation['description'],
            'amount' => $approval->amount !== null ? (float) $approval->amount : null,
            'requester_id' => $approval->requester_id,
            'requester' => $approval->requester ? new WorkActorResource($approval->requester) : null,
            'responder_id' => $approval->responded_by_id,
            'responder' => $approval->respondedBy ? new WorkActorResource($approval->respondedBy) : null,
            'channel_id' => $approval->channel_id,
            'created_at' => self::timestamp($approval->created_at),
            'responded_at' => self::timestamp($approval->responded_at),
            'source' => isset($presentation['source']) ? strtolower($presentation['source']) : null,
            'subject' => VfsSecretRedactor::redact($presentation['resource'] ?? null),
            'scope' => VfsSecretRedactor::redact($presentation['scope'] ?? null),
            'details' => VfsSecretRedactor::redact($presentation['details'] ?? null),
            'can_resolve' => $approval->status === 'pending'
                && app(ApprovalResolutionPolicy::class)->canResolve($approval, $request->user()),
        ];
    }
}
