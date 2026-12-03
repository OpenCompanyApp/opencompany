<?php

namespace App\Http\Resources\V1\Work;

use App\Http\Resources\V1\ActorResource;
use App\Models\ApprovalRequest;

/** Projects PHP's single human decision into the public Work and Chat quorum shape. */
trait ApprovalProgress
{
    /** @return array{required_approvals: int, decisions: list<array{actor: ActorResource, decision: string, decided_at: string}>} */
    private function approvalProgress(ApprovalRequest $approval): array
    {
        $decisions = [];
        if (in_array($approval->status, ['approved', 'rejected'], true) && $approval->responded_at !== null && $approval->decisionActor !== null) {
            $decisions[] = [
                'actor' => new ActorResource($approval->decisionActor),
                'decision' => $approval->status,
                'decided_at' => $approval->responded_at->utc()->toISOString(),
            ];
        }

        return ['required_approvals' => 1, 'decisions' => $decisions];
    }
}
