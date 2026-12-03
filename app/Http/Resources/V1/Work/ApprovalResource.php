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
    use ApprovalProgress;

    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ApprovalRequest $approval */
        $approval = $this->resource;
        $presentation = $approval->toArray();
        $status = $approval->effectiveStatus();
        $context = $approval->tool_execution_context ?? [];
        $purge = $approval->type === 'purge';
        $trash = $approval->type === 'trash';
        $retry = $purge && $status === 'approved' && $approval->purge_completed_at === null;
        $canAnswer = ($status === 'pending' || $retry)
            && app(ApprovalResolutionPolicy::class)->canResolve($approval, $request->user());

        return [
            ...$this->approvalProgress($approval),
            'id' => $approval->id,
            'type' => $approval->type,
            'status' => $status,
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
            'source' => $purge || $trash ? 'workspace_trash' : (isset($presentation['source']) ? strtolower($presentation['source']) : null),
            'subject' => VfsSecretRedactor::redact($presentation['resource'] ?? null),
            'scope' => VfsSecretRedactor::redact($presentation['scope'] ?? (
                $approval->runtimeRunId() !== null ? ($context['decision_scope'] ?? 'once') : null
            )),
            'details' => VfsSecretRedactor::redact($presentation['details'] ?? null),
            'expires_at' => self::timestamp($approval->expires_at),
            'purge' => $purge ? [
                'area' => $context['area'],
                'item_id' => $context['item_id'],
                'item_name' => VfsSecretRedactor::redact($context['item_name']),
                'item_count' => $context['item_count'],
                'completed_at' => self::timestamp($approval->purge_completed_at),
                'can_retry' => $retry && $canAnswer,
            ] : null,
            'trash' => $trash ? [
                'area' => $context['area'],
                'item_id' => $context['item_id'],
                'item_name' => VfsSecretRedactor::redact($context['item_name']),
                'item_count' => $context['item_count'],
                'location' => VfsSecretRedactor::redact($context['location']),
            ] : null,
            'can_resolve' => $status === 'pending' && $canAnswer,
        ];
    }
}
