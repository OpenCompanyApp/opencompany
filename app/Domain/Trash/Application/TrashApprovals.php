<?php

namespace App\Domain\Trash\Application;

use App\Domain\Authorization\Application\OnBehalfOf;
use App\Events\WorkApprovalChanged;
use App\Models\ApprovalRequest;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;

/** Persists review and requester identity for the reversible and permanent trash workflows. */
final class TrashApprovals
{
    public function __construct(private OnBehalfOf $onBehalfOf) {}

    /** @param array<string, mixed> $context Validated, workspace-scoped review summary and replay binding. */
    public function create(User $actor, Workspace $workspace, string $type, string $title, string $reason, ?User $principal, array $context): ApprovalRequest
    {
        return ApprovalRequest::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $workspace->id,
            'type' => $type,
            'title' => Str::limit($title, 255, ''),
            'description' => $reason,
            'requester_id' => $actor->id,
            'status' => 'pending',
            'expires_at' => now()->addHours(24),
            'tool_execution_context' => $context + ['on_behalf_of_user_id' => $principal?->id],
        ]);
    }

    public function currentPrincipal(): ?User
    {
        return $this->principal($this->onBehalfOf->currentPrincipalId());
    }

    /** @return array{User, User|null} Resolve the stored identities afresh, never using the responder's rights. */
    public function originalIdentities(ApprovalRequest $approval): array
    {
        return [
            User::query()->findOrFail($approval->requester_id),
            $this->principal($approval->tool_execution_context['on_behalf_of_user_id'] ?? null),
        ];
    }

    public function expire(ApprovalRequest $approval): void
    {
        $approval->forceFill(['status' => 'expired'])->save();
        safeBroadcast(new WorkApprovalChanged($approval), 'trash approval expiry');
    }

    /**
     * A restore starts a fresh live lifecycle. Close competing proposals for
     * the moved roots while they are locked, including individually proposed
     * children of a folder. A same-second restore cannot revive a proposal.
     */
    public function expireOverlapping(Workspace $workspace, TrashSelection $selection): void
    {
        $pending = ApprovalRequest::forWorkspace($workspace)->where('type', 'trash')->where('status', 'pending')
            ->where('tool_execution_context->area', $selection->area->value)
            ->whereIn('tool_execution_context->item_id', $selection->itemIds());
        foreach ($pending->lockForUpdate()->get() as $approval) {
            $this->expire($approval);
        }
    }

    /** Expire overdue trash and purge approvals without acquiring resource or storage locks. */
    public function expireOverdue(): void
    {
        $overdue = ApprovalRequest::query()->whereIn('type', ['trash', 'purge'])
            ->where('status', 'pending')->where('expires_at', '<=', now());
        foreach ($overdue->lazyById() as $candidate) {
            DB::transaction(function () use ($overdue, $candidate): void {
                $locked = (clone $overdue)->lockForUpdate()->find($candidate->id);
                if ($locked !== null) {
                    $this->expire($locked);
                }
            });
        }
    }

    private function principal(?string $id): ?User
    {
        if ($id === null) {
            return null;
        }
        $principal = User::query()->where('type', 'human')->find($id);
        abort_if($principal === null, 403, 'The original human principal is no longer available.');

        return $principal;
    }
}
