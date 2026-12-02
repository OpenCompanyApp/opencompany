<?php

namespace App\Domain\Agents\Application;

use App\Agents\Tools\ToolRegistry;
use App\Models\Channel;
use App\Models\Document;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use Illuminate\Validation\ValidationException;

/** Resolves v1 grant keys without creating references into another workspace. */
class AgentGrantTargets
{
    /** @param list<string> $keys Validated unique grant keys. */
    public function validate(Workspace $workspace, string $scope, array $keys, ToolRegistry $tools): void
    {
        if ($scope === 'integration') {
            if (array_diff($keys, $tools->getEffectiveIntegrationApps()) !== []) {
                throw ValidationException::withMessages(['keys' => 'Select an integration from the workspace catalog.']);
            }

            return;
        }

        $query = match ($scope) {
            'channel' => Channel::query(),
            'folder' => Document::query()->where('is_folder', true),
            'file_folder' => WorkspaceFile::query()->where('is_folder', true),
            default => throw new \LogicException('Expected an access grant scope.'),
        };

        // The wildcard is the existing file-folder-wide access grant.
        $ids = $scope === 'file_folder' ? array_diff($keys, ['*']) : $keys;
        abort_unless($query->where('workspace_id', $workspace->id)->whereIn('id', $ids)->count() === count($ids), 404);
    }
}
