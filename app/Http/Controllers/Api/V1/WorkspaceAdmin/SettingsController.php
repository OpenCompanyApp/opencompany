<?php

namespace App\Http\Controllers\Api\V1\WorkspaceAdmin;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Collaboration\Application\UpdateWorkspaceProfile;
use App\Domain\Settings\Application\SettingsCommands;
use App\Domain\Settings\Application\WorkspaceDiagnostics;
use App\Domain\Settings\Application\WorkspaceSettings;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\WorkspaceAdmin\UpdateSettingsRequest;
use App\Http\Requests\V1\WorkspaceAdmin\UpdateWorkspaceProfileRequest;
use App\Http\Resources\V1\WorkspaceAdmin\CommandResultResource;
use App\Http\Resources\V1\WorkspaceAdmin\DiagnosticsResource;
use App\Http\Resources\V1\WorkspaceAdmin\SettingsResource;
use App\Http\Resources\V1\WorkspaceAdmin\WorkspaceProfileResource;
use App\Models\AppSetting;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Http\JsonResponse;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/** Workspace admin settings and diagnostics, after the v1 tenant and write guards. */
class SettingsController
{
    public function __construct(private readonly AuthorizationService $authorization) {}

    public function show(EmptyRequest $request): SettingsResource
    {
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());

        return new SettingsResource(AppSetting::allWithDefaults());
    }

    /** Authorizes before persisting settings. The legacy action-policy storage key stays readable by Inertia. */
    public function update(UpdateSettingsRequest $request, WorkspaceSettings $settings): SettingsResource
    {
        $patch = $request->validated();
        $this->authorization->authorize($request->actor(), 'settings.update', workspace(), [
            'categories' => array_keys($patch),
        ]);
        if (isset($patch['policies']['action_policies'])) {
            $patch['policies']['action_policies'] = array_map(static function (array $policy): array {
                $policy['costThreshold'] = isset($policy['cost_threshold']) ? (float) $policy['cost_threshold'] : null;
                unset($policy['cost_threshold']);

                return $policy;
            }, $patch['policies']['action_policies']);
        }

        return new SettingsResource($settings->patch($patch));
    }

    public function profile(EmptyRequest $request): WorkspaceProfileResource
    {
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());

        return new WorkspaceProfileResource(workspace());
    }

    /** The profile patch includes a nullable override. The effective preset is always returned. */
    public function updateProfile(UpdateWorkspaceProfileRequest $request, UpdateWorkspaceProfile $profile): WorkspaceProfileResource
    {
        $this->authorization->authorize($request->actor(), 'settings.update', workspace());
        try {
            return new WorkspaceProfileResource($profile->update($request->actor(), workspace(), $request->validated()));
        } catch (UniqueConstraintViolationException $failure) {
            throw new ConflictHttpException('A workspace with this slug already exists.', $failure);
        }
    }

    /** Platform-wide logs remain subject to a separate operator decision. */
    public function diagnostics(EmptyRequest $request, WorkspaceDiagnostics $diagnostics): DiagnosticsResource
    {
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());
        $platform = $this->authorization->decide($request->actor(), 'settings.diagnostics.platform', workspace())->allowed();

        return new DiagnosticsResource($diagnostics->snapshot($platform));
    }

    /** Commands own their capability and audit trail, independently of profile updates. */
    public function command(EmptyRequest $request, SettingsCommands $commands, string $workspaceId, string $command): JsonResponse
    {
        $actor = $request->actor();
        $name = str_replace('-', '_', $command);
        $commands->authorize($actor, workspace(), $name);

        return app(IdempotentReplay::class)->run($request, function () use ($commands, $actor, $name): JsonResponse {
            $result = $commands->run($actor, workspace(), $name);
            abort_if($result['status'] !== 200, $result['status'], $result['message']);

            return (new CommandResultResource($result['message']))->response();
        });
    }
}
