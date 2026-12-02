<?php

namespace App\Domain\Collaboration\Application;

use App\Domain\Events\EventLog;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Support\Facades\DB;

/** Updates an authorized workspace's metadata and audits changes to its governance defaults. */
class UpdateWorkspaceProfile
{
    public function __construct(private readonly EventLog $events) {}

    /**
     * Serialize changes so the event always records the actual previous preset.
     *
     * @param  array<string, mixed>  $fields  Validated profile attributes.
     */
    public function update(User $actor, Workspace $workspace, array $fields): Workspace
    {
        return DB::transaction(function () use ($actor, $workspace, $fields): Workspace {
            $workspace = Workspace::query()->lockForUpdate()->findOrFail($workspace->id);
            $previousPreset = $workspace->governance_preset;

            $workspace->update($fields);

            // Governance changes are audited in the workspace event log.
            if (array_key_exists('governance_preset', $fields) && $previousPreset !== $workspace->governance_preset) {
                $this->events->record(
                    (string) $workspace->id,
                    'workspace.governance_preset_changed',
                    'internal',
                    ['type' => 'human', 'id' => (string) $actor->id],
                    payload: ['from' => $previousPreset, 'to' => $workspace->governance_preset],
                    subject: 'workspace:'.$workspace->id,
                );
            }

            return $workspace;
        });
    }
}
