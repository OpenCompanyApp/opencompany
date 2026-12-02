<?php

namespace App\Http\Controllers\Api;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Http\Controllers\Controller;
use App\Models\AgentPermission;
use App\Models\User;
use App\Agents\Tools\ToolRegistry;
use Illuminate\Http\Request;
use App\Domain\Agents\Application\ReplaceAgentGrants;

/**
 * Reads and replaces an agent's grants (tools, channels, document folders,
 * file folders, integrations).
 *
 * Authorization (GIN-1201): replacing grants is `agent.update_grants`, an
 * admin capability; an agent's manager cannot widen what it may do. Every
 * replacement is recorded in the authorization ledger with the before and
 * after grant sets (ids and flags only).
 */
class AgentPermissionController extends Controller
{
    public function __construct(
        private ToolRegistry $toolRegistry,
        private AuthorizationService $authorization,
        private ReplaceAgentGrants $replace,
    ) {}

    /**
     * Get all permissions for an agent, organized by scope type.
     */
    public function index(Request $request, string $id): \Illuminate\Http\JsonResponse
    {
        $agent = User::where('type', 'agent')->where('workspace_id', workspace()->id)->findOrFail($id);
        $this->authorization->authorize($request->user(), 'agent.read', $agent);

        return response()->json([
            'tools' => $this->toolRegistry->getAllToolsMeta($agent),
            'channelIds' => AgentPermission::forAgent($id)->channels()->allowed()->pluck('scope_key')->values(),
            'folderIds' => AgentPermission::forAgent($id)->folders()->allowed()->pluck('scope_key')->values(),
        ]);
    }

    /**
     * Bulk update tool permissions for an agent.
     */
    public function updateTools(Request $request, string $id): \Illuminate\Http\JsonResponse
    {
        $this->authorizeGrants($request, $id);
        $validated = $request->validate([
            'tools' => 'required|array',
            'tools.*.scopeKey' => 'required|string',
            'tools.*.permission' => 'required|in:allow,deny',
            'tools.*.requiresApproval' => 'required|boolean',
        ]);

        $agent = $this->replace->handle(workspace(), $request->user(), $id, 'tool', array_map(fn (array $tool) => [
                'scope_key' => $tool['scopeKey'],
                'permission' => $tool['permission'],
                'requires_approval' => (bool) $tool['requiresApproval'],
            ], $validated['tools']));

        return response()->json([
            'tools' => $this->toolRegistry->getAllToolsMeta($agent),
        ]);
    }

    /**
     * Set allowed channels for an agent.
     * Empty array = unrestricted (no channel permissions enforced).
     */
    public function updateChannels(Request $request, string $id): \Illuminate\Http\JsonResponse
    {
        $this->authorizeGrants($request, $id);
        $validated = $request->validate([
            'channels' => 'present|array',
            'channels.*' => 'string',
        ]);

        $this->replace->handle(workspace(), $request->user(), $id, 'channel', $validated['channels']);

        return response()->json([
            'channelIds' => AgentPermission::forAgent($id)->channels()->allowed()->pluck('scope_key')->values(),
        ]);
    }

    /**
     * Set enabled integrations for an agent.
     * Accepts list of enabled integration app names.
     */
    public function updateIntegrations(Request $request, string $id): \Illuminate\Http\JsonResponse
    {
        $this->authorizeGrants($request, $id);
        $validated = $request->validate([
            'integrations' => 'present|array',
            'integrations.*' => 'string|in:' . implode(',', $this->toolRegistry->getEffectiveIntegrationApps()),
        ]);

        $this->replace->handle(workspace(), $request->user(), $id, 'integration', $enabled = $validated['integrations']);

        return response()->json([
            'enabledIntegrations' => $enabled,
        ]);
    }

    /**
     * Set allowed file system folders for an agent.
     * Empty array = home folder only (default). ['*'] = unrestricted.
     */
    public function updateFileFolders(Request $request, string $id): \Illuminate\Http\JsonResponse
    {
        $this->authorizeGrants($request, $id);
        $validated = $request->validate([
            'folders' => 'present|array',
            'folders.*' => 'string',
        ]);

        $this->replace->handle(workspace(), $request->user(), $id, 'file_folder', $validated['folders']);

        return response()->json([
            'fileFolderIds' => AgentPermission::forAgent($id)
                ->where('scope_type', 'file_folder')->where('permission', 'allow')
                ->pluck('scope_key')->values(),
        ]);
    }

    /**
     * Set allowed document folders for an agent.
     * Empty array = unrestricted (no folder permissions enforced).
     */
    public function updateFolders(Request $request, string $id): \Illuminate\Http\JsonResponse
    {
        $this->authorizeGrants($request, $id);
        $validated = $request->validate([
            'folders' => 'present|array',
            'folders.*' => 'string',
        ]);

        $this->replace->handle(workspace(), $request->user(), $id, 'folder', $validated['folders']);

        return response()->json([
            'folderIds' => AgentPermission::forAgent($id)->folders()->allowed()->pluck('scope_key')->values(),
        ]);
    }

    /** The agent in this workspace, after `agent.update_grants` is allowed. */
    private function authorizeGrants(Request $request, string $id): User
    {
        $agent = User::where('type', 'agent')->where('workspace_id', workspace()->id)->findOrFail($id);
        $this->authorization->authorize($request->user(), 'agent.update_grants', $agent);

        return $agent;
    }
}
