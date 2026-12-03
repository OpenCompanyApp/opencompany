<?php

namespace App\Http\Resources\V1\Trash;

use App\Http\Resources\V1\V1Resource;
use App\Http\Resources\V1\Work\ApprovalResource;
use App\Models\ApprovalRequest;
use Illuminate\Http\Request;

/** A parked trash or purge and the Work endpoints and topic used to review it. */
final class PendingActionResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ApprovalRequest $approval */
        $approval = $this->resource;
        $url = '/api/v1/workspaces/'.rawurlencode((string) $approval->workspace_id).'/approvals/'.rawurlencode($approval->id);

        return [
            'approval' => new ApprovalResource($approval),
            'approval_url' => $url,
            'decision_url' => $url.'/decide',
            'approver_roles' => ['owner', 'admin', 'approver'],
            'watch_channel' => 'workspace.'.$approval->workspace_id.'.approvals',
        ];
    }
}
