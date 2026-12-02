<?php

namespace App\Http\Controllers\Api\V1\Agents;

use App\Domain\Agents\Application\ReplaceAgentGrants;
use App\Events\AgentChanged;
use App\Http\Requests\V1\Agents\ReplaceAccessGrantsRequest;
use App\Http\Requests\V1\Agents\ReplaceToolGrantsRequest;
use Illuminate\Http\Response;

/** Admin-only replacements of workspace-scoped agent grants. */
class AgentGrantController
{
    public function __construct(private ReplaceAgentGrants $replace) {}

    /** Replace the entries in the tool grant collection. */
    public function tools(ReplaceToolGrantsRequest $request, string $workspace, string $agent): Response
    {
        $updated = $this->replace->handle(workspace(), $request->actor(), $agent, 'tool', $request->validated('grants'));
        safeBroadcast(new AgentChanged($updated), 'agent grants');

        return response()->noContent();
    }

    /** Replace one access scope, resolving every submitted ID inside the workspace. */
    public function access(ReplaceAccessGrantsRequest $request, string $workspace, string $agent, string $scope): Response
    {
        $kind = match ($scope) {
            'channels' => 'channel',
            'document-folders' => 'folder',
            'file-folders' => 'file_folder',
            'integrations' => 'integration',
            default => abort(404),
        };
        $keys = $request->validated('keys');
        $updated = $this->replace->handle(workspace(), $request->actor(), $agent, $kind, $keys, verifyTargets: true);
        safeBroadcast(new AgentChanged($updated), 'agent grants');

        return response()->noContent();
    }
}
