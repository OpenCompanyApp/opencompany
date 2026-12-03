<?php

namespace App\Domain\Trash\Application;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Work\Application\ApprovalDecisions;
use App\Events\WorkApprovalChanged;
use App\Models\ApprovalRequest;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/**
 * Parks a Company DELETE on a human approval and replays its exact selection
 * with the original identities. No data move happens before the decision.
 */
final class GovernedTrash
{
    public function __construct(
        private TrashPolicy $policy,
        private TrashApprovals $approvals,
        private ApprovalDecisions $decisions,
    ) {}

    /** Return a pending approval, a committed denial, or null for a completed move. */
    public function request(User $actor, Workspace $workspace, TrashArea $area, string $id, ?string $tableId = null): ApprovalRequest|AuthorizationDenied|null
    {
        return DB::transaction(function () use ($actor, $workspace, $area, $id, $tableId): ApprovalRequest|AuthorizationDenied|null {
            $workspace = $this->policy->lockWorkspace($workspace->id);
            $selection = TrashSelection::lock($workspace, $area, $id, $tableId);
            $principal = $this->approvals->currentPrincipal();
            try {
                $selection->authorizeDocuments($workspace, $actor, $principal);
            } catch (AuthorizationDenied $denied) {
                return $denied;
            }

            $decision = $this->policy->decideTransition($actor, $workspace, 'delete', $area->subjectType(), $selection->root, $principal);
            if ($decision->denied()) {
                return new AuthorizationDenied('trash.delete', $decision);
            }

            if ($decision->allowed()) {
                $selection->apply($workspace, $actor, $principal);
                $this->approvals->expireOverlapping($workspace, $selection);

                return null;
            }

            $context = $selection->context($tableId);
            // The workspace lock serializes logical duplicates even when a
            // client submits another key. Never reuse another identity's request.
            $existing = ApprovalRequest::forWorkspace($workspace)->where('type', 'trash')
                ->where('requester_id', $actor->id)->where('status', 'pending')->where('expires_at', '>', now())
                ->where('tool_execution_context->selection_hash', $context['selection_hash'])
                ->get()->first(fn (ApprovalRequest $approval) => ($approval->tool_execution_context['on_behalf_of_user_id'] ?? null) === $principal?->id);

            return $existing ?? $this->approvals->create(
                $actor, $workspace, 'trash', 'Move '.Str::limit($context['item_name'], 240, '…').' to trash', $decision->reason, $principal, $context,
            );
        });
    }

    /** Rejection and expiry leave the selection live. Approval and the move commit together. */
    public function resolve(ApprovalRequest $approval, string $status, ?User $responder, string $scope, ?Workspace $visibleIn): bool
    {
        // Transports outside Work still inherit the current document sharing
        // rules for human responders. The shared policy denies agents first.
        if ($visibleIn === null && $responder?->type === 'human' && $approval->workspace_id !== null) {
            $visibleIn = Workspace::query()->findOrFail($approval->workspace_id);
        }
        $result = $this->decisions->underLock($approval, $responder, $visibleIn,
            function (Workspace $workspace, ApprovalRequest $locked, User $responder) use ($status, $scope): bool|AuthorizationDenied|ValidationException|ConflictHttpException {
                if ($locked->effectiveStatus() === 'expired') {
                    if ($locked->status === 'pending') {
                        $this->approvals->expire($locked);
                    }

                    return new ConflictHttpException('This approval has expired.');
                }
                if ($locked->status !== 'pending') {
                    return false;
                }
                if ($scope !== 'once') {
                    return $this->decisions->invalidScope();
                }

                if ($status === 'rejected') {
                    return $this->claim($workspace, $locked, $status, $responder);
                }

                $context = $locked->tool_execution_context;
                $area = TrashArea::from($context['area']);
                try {
                    $selection = TrashSelection::lock($workspace, $area, $context['item_id'], $context['table_id']);
                } catch (ModelNotFoundException) {
                    return new ConflictHttpException('This proposal no longer matches the live trash selection.');
                }
                if ($selection->context($context['table_id'])['selection_hash'] !== $context['selection_hash']) {
                    return new ConflictHttpException('This proposal no longer matches the live trash selection.');
                }

                [$actor, $principal] = $this->approvals->originalIdentities($locked);
                try {
                    $selection->authorizeDocuments($workspace, $actor, $principal);
                } catch (AuthorizationDenied $denied) {
                    return $denied;
                }
                $decision = $this->policy->decideTransition($actor, $workspace, 'delete', $area->subjectType(), $selection->root, $principal);
                if ($decision->denied()) {
                    return new AuthorizationDenied('trash.delete', $decision);
                }

                // Only this locked proposal can satisfy the gate. The fresh
                // decision still enforces all hard denials for both identities.
                return $this->claim($workspace, $locked, $status, $responder, function () use ($selection, $workspace, $actor, $principal, $locked): void {
                    $selection->apply($workspace, $actor, $principal, $locked);
                    $this->approvals->expireOverlapping($workspace, $selection);
                });
            });

        if ($result instanceof AuthorizationDenied) {
            throw $result;
        }
        $approval->refresh();

        return $result;
    }

    /** Claim before applying the optional move, then publish the committed outcome. */
    private function claim(Workspace $workspace, ApprovalRequest $approval, string $status, User $responder, ?\Closure $apply = null): bool|ValidationException|ConflictHttpException
    {
        $claimed = $this->decisions->claim($workspace, $approval, $status, $responder, 'once', null);
        if ($claimed === true) {
            $apply?->__invoke();
            safeBroadcast(new WorkApprovalChanged($approval), 'trash decision');
        }

        return $claimed;
    }
}
