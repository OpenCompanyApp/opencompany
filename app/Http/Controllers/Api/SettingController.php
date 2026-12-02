<?php

namespace App\Http\Controllers\Api;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Settings\Application\SettingsCommands;
use App\Domain\Settings\Application\WorkspaceDiagnostics;
use App\Domain\Settings\Application\WorkspaceSettings;
use App\Http\Controllers\Controller;
use App\Models\AppSetting;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\Rule;

/**
 * Workspace settings, diagnostics and settings commands.
 *
 * Authorization (ROADMAP P0 item 8; GIN-1149): every endpoint asks
 * AuthorizationService (`settings.read`, `settings.update`,
 * `settings.command.<name>`); the `workspace.admin` route middleware stays
 * as defense in depth. Commands are separate, separately authorized and
 * audited (SettingsCommands). Diagnostics are workspace-scoped; the shared
 * application log tail is platform data and is returned only to a platform
 * operator (`settings.diagnostics.platform`, config/authorization.php), never
 * to a workspace admin as such.
 */
class SettingController extends Controller
{
    public function __construct(private readonly AuthorizationService $authorization) {}

    /**
     * Get all settings grouped by category, merged with defaults.
     */
    public function index(Request $request): JsonResponse
    {
        $this->authorization->authorize($request->user(), 'settings.read', workspace());

        return response()->json(AppSetting::allWithDefaults());
    }

    /**
     * Update settings for a specific category.
     */
    public function update(Request $request): JsonResponse
    {
        $this->authorization->authorize($request->user(), 'settings.update', workspace(), [
            'category' => (string) $request->input('category'),
            'keys' => array_keys((array) $request->input('settings', [])),
        ]);

        $request->validate([
            'category' => 'required|string|in:organization,agents,notifications,policies,memory,web',
            'settings' => 'required|array',
        ]);

        $category = $request->input('category');
        $settings = $request->input('settings');
        $embeddingModelChanged = app(WorkspaceSettings::class)->update($category, $settings);

        return response()->json([
            'message' => $embeddingModelChanged
                ? 'Settings updated. Embedding data has been reset for the new model.'
                : 'Settings updated.',
            'settings' => AppSetting::getByCategory($category),
        ]);
    }

    /**
     * Legacy single endpoint for the settings UI: dispatches to the same
     * separately authorized command as POST /settings/commands/{command}.
     */
    public function dangerAction(Request $request, SettingsCommands $commands): JsonResponse
    {
        $request->validate([
            'action' => ['required', 'string', Rule::in(SettingsCommands::names())],
        ]);

        return $this->runCommand($request, $commands, (string) $request->input('action'));
    }

    /** Run one settings command (authorized and audited per command). */
    public function command(Request $request, SettingsCommands $commands, string $command): JsonResponse
    {
        if (! in_array($command, SettingsCommands::names(), true)) {
            return response()->json(['message' => 'Unknown command.'], 404);
        }

        return $this->runCommand($request, $commands, $command);
    }

    private function runCommand(Request $request, SettingsCommands $commands, string $command): JsonResponse
    {
        $result = $commands->run($request->user(), workspace(), $command);

        return response()->json(['message' => $result['message']], $result['status']);
    }

    public function debug(Request $request): JsonResponse
    {
        $this->authorization->authorize($request->user(), 'settings.read', workspace());

        // Invariant: the shared log file spans every workspace; only a
        // platform operator sees it (decision recorded when denied).
        $platform = $this->authorization->decide($request->user(), 'settings.diagnostics.platform', workspace())->allowed();

        return response()->json(app(WorkspaceDiagnostics::class)->snapshot($platform));
    }
}
