<?php

namespace App\Http\Controllers\Api\V1\WorkspaceAdmin;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Files\Application\ManageWorkspaceDisks;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\WorkspaceAdmin\DiskConfigurationResource;

/** Restricts editable disk configuration to admins. File-picker disk summaries are shared separately. */
class DiskConfigurationController
{
    /** Resolve the disk in the path workspace before authorizing access to its settings. */
    public function show(EmptyRequest $request, ManageWorkspaceDisks $disks, AuthorizationService $authorization, string $workspaceId, string $disk): DiskConfigurationResource
    {
        $workspace = workspace();
        $target = $disks->find($workspace, $disk);
        $authorization->authorize($request->actor(), 'settings.read', $workspace);

        return new DiskConfigurationResource($target);
    }
}
