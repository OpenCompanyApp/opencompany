<?php

namespace App\Http\Controllers\Api\V1\Agents;

use App\Agents\Tools\ToolRegistry;
use App\Domain\Agents\Application\AgentGrantTargets;
use App\Domain\Agents\Application\ManageWorkspaceAgent;
use App\Domain\Agents\Application\ReplaceAgentGrants;
use App\Domain\Authorization\Application\AuthorizationService;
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
    public function access(
        ReplaceAccessGrantsRequest $request,
        string $workspace,
        string $agent,
        string $scope,
        ManageWorkspaceAgent $agents,
        AuthorizationService $authorization,
        AgentGrantTargets $targets,
        ToolRegistry $tools,
    ): Response {
        $tenant = workspace();
        $target = $agents->find($tenant, $agent);
        $authorization->authorize($request->actor(), 'agent.update_grants', $target, workspace: $tenant);
        $kind = match ($scope) {
            'channels' => 'channel',
            'document-folders' => 'folder',
            'file-folders' => 'file_folder',
            'integrations' => 'integration',
        };
        $keys = $request->validated('keys');
        $targets->validate($tenant, $kind, $keys, $tools);
        $updated = $this->replace->handle($tenant, $request->actor(), $agent, $kind, $keys);
        safeBroadcast(new AgentChanged($updated), 'agent grants');

        return response()->noContent();
    }
}
