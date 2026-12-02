<?php

namespace App\Domain\Trash\Application;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Authorization\Application\OnBehalfOf;
use App\Domain\Files\Application\WorkspaceFileTrash;
use App\Domain\Work\Application\ApprovalDecisions;
use App\Events\WorkApprovalChanged;
use App\Models\ApprovalRequest;
use App\Models\DataTable;
use App\Models\Routine;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/**
 * Coordinates permission, durable approval, and permanent removal for v1 trash.
 * Workspace and root locks serialize requests, restores and retention claims.
 * Work owns responder policy, and the storage services own what gets removed.
 */
final class GovernedPurge
{
    private const APPROVAL_HOURS = 24;

    private const FINISH_FILE = 'finish_file';

    public function __construct(
        private TrashPolicy $policy,
        private WorkspaceFileTrash $files,
        private DefinitionTrash $definitions,
        private OnBehalfOf $onBehalfOf,
        private ApprovalDecisions $decisions,
    ) {}

    /**
     * Under the caller's receipt transaction, delete a definition, claim a file
     * purge, or return the single approval for this trash entry. The approval
     * stores only the exact target and its review summary, never storage paths.
     */
    public function request(User $actor, Workspace $workspace, PurgeArea $area, string $id): ApprovalRequest|AuthorizationDenied|null
    {
        $workspace = $this->policy->lockWorkspace($workspace->id);
        $root = $this->root($workspace, $area, $id);
        $principal = $this->principal($this->onBehalfOf->currentPrincipalId());
        $decision = $this->policy->decidePurge($actor, $workspace, $area, $root, $principal);
        if ($decision->denied()) {
            return new AuthorizationDenied('trash.purge', $decision);
        }

        $existing = $root->purgeApproval()->where('workspace_id', $workspace->id)->first();
        if ($existing?->status === 'approved' && $existing->purge_completed_at === null) {
            // Keep an interrupted file operation bound to its original requester
            // and approval, including after a preset change.
            return $existing;
        }

        if ($decision->requiresApproval()) {
            if ($existing?->effectiveStatus() === 'pending') {
                return $existing;
            }

            return $this->createApproval($actor, $workspace, $area, $root, $principal, $decision->reason);
        }

        if ($root instanceof WorkspaceFile) {
            $this->files->claimPurge($workspace, $root, null);
        } else {
            $this->definitions->finishPurge($workspace, $root, $actor, principal: $principal);
        }

        return null;
    }

    /** Finish a direct file purge only after the non-restorable marker has committed. */
    public function finishDirectFile(User $actor, Workspace $workspace, string $id): void
    {
        $principal = $this->principal($this->onBehalfOf->currentPrincipalId());
        DB::transaction(function () use ($actor, $workspace, $id, $principal): void {
            $workspace = $this->policy->lockWorkspace($workspace->id);
            $root = $this->files->query($workspace)->lockForUpdate()->find($id);
            if ($root === null) {
                return; // A concurrent request completed this claim.
            }
            abort_unless($root->purge_started_at !== null && $root->purge_approval_id === null, 409);
            $this->files->finishPurge($workspace, $root, $actor, principal: $principal);
        });
    }

    /**
     * Authorize the responder and resolve the Work decision. Definitional purge and
     * approval commit together. For files the approved decision and storage
     * marker commit before touching bytes. An interrupted approved file purge
     * may resume through another approved decision against this same record.
     */
    public function resolve(
        ApprovalRequest $approval,
        string $status,
        ?User $responder,
        string $scope = 'once',
        ?Workspace $visibleIn = null,
    ): bool {
        $result = $this->decisions->underLock($approval, $responder, $visibleIn, function (Workspace $workspace, ApprovalRequest $locked, User $responder) use ($status, $scope): bool|string|AuthorizationDenied|ValidationException|ConflictHttpException {
            if ($locked->effectiveStatus() === 'expired') {
                if ($locked->status === 'pending') {
                    $this->expire($locked);
                }

                return new ConflictHttpException('This approval has expired.');
            }
            if ($locked->status !== 'pending') {
                return $status === 'approved' && $scope === 'once'
                    && $locked->status === 'approved' && $locked->purge_completed_at === null
                    ? self::FINISH_FILE
                    : false;
            }
            if ($scope !== 'once') {
                // Workspace trash cards bind a deletion target, not a tool call.
                return $this->decisions->invalidScope();
            }

            if ($status === 'rejected') {
                $this->answer($locked, $status, $responder);
                safeBroadcast(new WorkApprovalChanged($locked), 'purge rejection');

                return true;
            }

            $area = $this->approvalArea($locked);
            $root = $this->approvedRoot($workspace, $area, $locked);
            [$actor, $principal] = $this->originalIdentities($locked);
            $decision = $this->policy->decidePurge($actor, $workspace, $area, $root, $principal);
            if ($decision->denied()) {
                // Commit the denial to the ledger without consuming the approval.
                return new AuthorizationDenied('trash.purge', $decision);
            }

            // Only this locked, pending, matching approval satisfies the gate.
            $this->answer($locked, $status, $responder);
            if ($root instanceof WorkspaceFile) {
                $this->files->claimPurge($workspace, $root, $locked);
                safeBroadcast(new WorkApprovalChanged($locked), 'purge decision');

                return self::FINISH_FILE;
            }

            $this->definitions->finishPurge($workspace, $root, $actor, $locked, $principal);
            $this->complete($locked);

            return true;
        });

        if ($result instanceof AuthorizationDenied) {
            throw $result;
        }
        if ($result === self::FINISH_FILE) {
            $result = $this->finishApprovedFile($approval);
        }

        $approval->refresh();

        return $result;
    }

    /** Expire overdue approvals without acquiring any resource or storage lock. */
    public function expireOverdueApprovals(): void
    {
        $overdue = ApprovalRequest::query()->where('type', 'purge')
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

    /**
     * Recheck original identity and target before resuming the durable claim.
     * Concurrent retries either finish once or receive a conflict after commit.
     */
    private function finishApprovedFile(ApprovalRequest $approval): bool
    {
        $result = DB::transaction(function () use ($approval): bool|AuthorizationDenied {
            $workspace = $this->policy->lockWorkspace((string) $approval->workspace_id);
            $locked = ApprovalRequest::forWorkspace($workspace)->where('type', 'purge')->lockForUpdate()->findOrFail($approval->id);
            if ($locked->status !== 'approved' || $locked->purge_completed_at !== null) {
                return false;
            }

            abort_unless($this->approvalArea($locked) === PurgeArea::Files, 409);
            $root = $this->approvedRoot($workspace, PurgeArea::Files, $locked);
            abort_unless($root instanceof WorkspaceFile && $root->purge_started_at !== null, 409);
            [$actor, $principal] = $this->originalIdentities($locked);
            $decision = $this->policy->decidePurge($actor, $workspace, PurgeArea::Files, $root, $principal);
            if ($decision->denied()) {
                return new AuthorizationDenied('trash.purge', $decision);
            }

            $this->files->finishPurge($workspace, $root, $actor, $locked, $principal);
            $this->complete($locked);

            return true;
        });

        if ($result instanceof AuthorizationDenied) {
            throw $result;
        }

        return $result;
    }

    /** Resolve an approval target only in its own workspace and trash lifecycle. */
    private function approvedRoot(Workspace $workspace, PurgeArea $area, ApprovalRequest $approval): DataTable|Routine|WorkspaceFile
    {
        $root = $this->root($workspace, $area, (string) ($approval->tool_execution_context['item_id'] ?? ''), optional: true);
        if ($root === null || $root->purge_approval_id !== $approval->id) {
            throw new ConflictHttpException('This approval no longer applies to the current trash entry.');
        }

        return $root;
    }

    /** @return ($optional is true ? DataTable|Routine|WorkspaceFile|null : DataTable|Routine|WorkspaceFile) */
    private function root(Workspace $workspace, PurgeArea $area, string $id, bool $optional = false): DataTable|Routine|WorkspaceFile|null
    {
        abort_unless($area === PurgeArea::Tables ? Str::isUuid($id) : ($id !== '' && strlen($id) <= 255), 404);
        $root = match ($area) {
            PurgeArea::Files => $this->files->query($workspace)->lockForUpdate()->find($id),
            PurgeArea::Tables => $this->definitions->query($workspace, DataTable::class)->lockForUpdate()->find($id),
            PurgeArea::Routines => $this->definitions->query($workspace, Routine::class)->lockForUpdate()->find($id),
        };
        abort_if(! $optional && $root === null, 404);
        if ($root instanceof DataTable || $root instanceof Routine) {
            $this->definitions->requireMutable($root);
        }

        return $root;
    }

    private function createApproval(User $actor, Workspace $workspace, PurgeArea $area, DataTable|Routine|WorkspaceFile $root, ?User $principal, string $reason): ApprovalRequest
    {
        $name = $root instanceof WorkspaceFile ? ($root->metadata['trash']['original_name'] ?? $root->name) : $root->name;
        $approval = ApprovalRequest::query()->create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $workspace->id,
            'type' => 'purge',
            'title' => 'Permanently remove '.Str::limit($name, 220),
            'description' => $reason,
            'requester_id' => $actor->id,
            'status' => 'pending',
            'expires_at' => now()->addHours(self::APPROVAL_HOURS),
            'tool_execution_context' => [
                'area' => $area->value,
                'item_id' => $root->id,
                'item_name' => $name,
                'item_count' => $root instanceof WorkspaceFile ? $this->files->purgeItemCount($workspace, $root) : 1,
                'on_behalf_of_user_id' => $principal?->id,
            ],
        ]);
        $root->forceFill(['purge_approval_id' => $approval->id])->save();

        return $approval;
    }

    /** @return array{User, User|null} Fresh identities from the approval, never the responder. */
    private function originalIdentities(ApprovalRequest $approval): array
    {
        $actor = User::query()->findOrFail($approval->requester_id);

        return [$actor, $this->principal($approval->tool_execution_context['on_behalf_of_user_id'] ?? null)];
    }

    private function principal(?string $id): ?User
    {
        if ($id === null) {
            return null;
        }
        $principal = User::query()->find($id);
        abort_if($principal === null || $principal->type === 'agent', 403, 'The original human principal is no longer available.');

        return $principal;
    }

    private function approvalArea(ApprovalRequest $approval): PurgeArea
    {
        return PurgeArea::from($approval->tool_execution_context['area']);
    }

    private function answer(ApprovalRequest $approval, string $status, User $responder): void
    {
        $approval->forceFill(['status' => $status, 'responded_by_id' => $responder->id, 'responded_at' => now()])->save();
    }

    private function complete(ApprovalRequest $approval): void
    {
        $approval->forceFill(['purge_completed_at' => now()])->save();
        safeBroadcast(new WorkApprovalChanged($approval), 'purge completion');
    }

    private function expire(ApprovalRequest $approval): void
    {
        $approval->forceFill(['status' => 'expired'])->save();
        safeBroadcast(new WorkApprovalChanged($approval), 'purge approval expiry');
    }
}
