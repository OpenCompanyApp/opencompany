<?php

namespace App\Domain\Trash\Application;

use App\Agents\Runtime\ActiveAgentRun;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Authorization\Policy\ActionClassifier;
use App\Domain\Authorization\Policy\PresetGates;
use App\Domain\Events\Causality;
use App\Domain\Events\EventLog;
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

    /** Retention can only purge in a preset that permits automatic purge. */
    public function allowsRetentionPurge(Workspace $workspace): bool
    {
        return $this->presets->gate(ActionClassifier::PURGE, $workspace->effectiveGovernancePreset()) === PresetGates::ALLOW;
    }

    /** Record the outcome inside the mutation transaction with no content or storage details. */
    public function record(?User $actor, Workspace $workspace, string $operation, string $type, Model $record): void
    {
        $run = app()->bound(ActiveAgentRun::class) ? app(ActiveAgentRun::class)->recordOrNull() : null;

        $this->events->record(
            (string) $workspace->id,
            $type.'.'.$operation,
            'workspace_trash',
            ['type' => $actor === null ? 'system' : ($actor->type === 'agent' ? 'agent' : 'human'), 'id' => $actor?->id],
            subject: (string) $record->getKey(),
            causality: $run?->causality_id === null ? null : new Causality($run->causality_id, $run->causality_depth),
            runId: $run?->id,
        );
    }
}
