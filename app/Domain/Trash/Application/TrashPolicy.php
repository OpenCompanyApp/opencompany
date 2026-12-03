<?php

namespace App\Domain\Trash\Application;

use App\Agents\Runtime\ActiveAgentRun;
use App\Domain\Authorization\Application\AuthorizationLedger;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Authorization\Engine\Decision;
use App\Domain\Authorization\Policy\ActionClassifier;
use App\Domain\Authorization\Policy\PresetGates;
use App\Domain\Events\Causality;
use App\Domain\Events\EventLog;
use App\Models\ApprovalRequest;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Model;

/**
 * Shared policy and outcome logging for workspace trash. Agent mutations
 * arrive through the gated tool pipeline and keep its scoped approvals.
 * Purge is a human-only HTTP action or trusted retention maintenance.
 */
final class TrashPolicy
{
    public const RETENTION_DAYS = 30;

    public function __construct(
        private AuthorizationService $authorization,
        private EventLog $events,
        private PresetGates $presets,
        private AuthorizationLedger $ledger,
    ) {}

    /** Authorize a domain mutation before changing records or touching bytes. */
    public function authorize(User $actor, Workspace $workspace, string $operation, string $type, Model $record): void
    {
        if ($actor->type === 'agent' && $operation !== 'purge') {
            abort_unless($actor->workspace_id === $workspace->id, 404);

            return;
        }

        $this->authorization->authorize($actor, 'workspace.write', [
            'type' => $type,
            'id' => (string) $record->getKey(),
            'workspace_id' => (string) $record->getAttribute('workspace_id'),
        ], context: ['trash_operation' => $operation], workspace: $workspace);
    }

    /**
     * Evaluate the current gate on the exact trash root and original identities.
     * HTTP purge is human-only. If a delegated human principal is present,
     * preserve that principal's access intersection during replay too.
     */
    public function decidePurge(User $actor, Workspace $workspace, PurgeArea $area, Model $root, ?User $principal): Decision
    {
        return $this->decideTransition($actor, $workspace, 'purge', $area->subjectType(), $root, $principal);
    }

    /**
     * Evaluate the preset and hard denials on the exact workspace target.
     * The engine intersects agent permissions. A delegated HTTP human must
     * also keep the principal's independent workspace write capability.
     */
    public function decideTransition(User $actor, Workspace $workspace, string $operation, string $type, Model $root, ?User $principal): Decision
    {
        $subject = ['type' => $type, 'id' => (string) $root->getKey(), 'workspace_id' => $workspace->id];
        $context = ['trash_operation' => $operation];
        $decision = $this->authorization->decide($actor, 'workspace.write', $subject, $context, $principal, $workspace);
        if (! $decision->denied() && $principal !== null && ! $principal->is($actor)) {
            $principalDecision = $this->authorization->decide($principal, 'workspace.write', $subject, $context, workspace: $workspace);
            if ($principalDecision->denied()) {
                return $principalDecision;
            }
        }

        return $decision;
    }

    /**
     * Serialize trash transitions and preset edits inside the caller's
     * transaction. PostgreSQL must still allow foreign-key checks from
     * concurrent ledger inserts, which can be waiting on the same ledger tail.
     */
    public function lockWorkspace(string $id): Workspace
    {
        return Workspace::lockForTransition($id);
    }

    /** Retention can only purge in a preset that permits automatic purge. */
    public function allowsRetentionPurge(Workspace $workspace): bool
    {
        return $this->presets->gate(ActionClassifier::PURGE, $workspace->effectiveGovernancePreset()) === PresetGates::ALLOW;
    }

    /** Record the outcome inside the mutation transaction with no content or storage details. */
    public function record(?User $actor, Workspace $workspace, string $operation, string $type, Model $record, ?ApprovalRequest $approval = null, ?User $principal = null): void
    {
        $run = app()->bound(ActiveAgentRun::class) ? app(ActiveAgentRun::class)->recordOrNull() : null;

        $identity = ['type' => $actor === null ? 'system' : ($actor->type === 'agent' ? 'agent' : 'human'), 'id' => $actor?->id];
        $details = $approval === null ? null : [
            'approval_id' => $approval->id,
            'on_behalf_of_id' => $principal?->id,
        ];

        if ($operation === 'purge' || ($operation === 'delete' && $approval !== null)) {
            $outcome = $operation === 'purge' ? 'purged' : 'moved_to_trash';
            $this->ledger->recordChange(
                (string) $workspace->id,
                'trash.'.$outcome,
                $identity,
                ['type' => $type, 'id' => (string) $record->getKey()],
                $details ?? [],
                reasonCode: $outcome,
                onBehalfOfId: $principal?->id,
            );
        }

        $this->events->record(
            (string) $workspace->id,
            $type.'.'.$operation,
            'workspace_trash',
            $identity,
            payload: $details,
            subject: (string) $record->getKey(),
            causality: $run?->causality_id === null ? null : new Causality($run->causality_id, $run->causality_depth),
            runId: $run?->id,
        );
    }
}
