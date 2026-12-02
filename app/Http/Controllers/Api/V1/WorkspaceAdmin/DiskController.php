<?php

namespace App\Http\Controllers\Api\V1\WorkspaceAdmin;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Settings\Application\ManageWorkspaceDisks;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Requests\V1\WorkspaceAdmin\WriteDiskRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\WorkspaceAdmin\DiskResource;
use App\Models\WorkspaceDisk;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

/** Admin-only storage disk endpoints. Files are managed by the separate files area. */
class DiskController
{
    public function __construct(
        private readonly ManageWorkspaceDisks $disks,
        private readonly AuthorizationService $authorization,
    ) {}

    public function index(CursorRequest $request): CursorResourceCollection
    {
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && Str::isUuid($id)]);
        $page = $this->disks->query(workspace())->withCount('files')->orderBy('id')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, DiskResource::class);
    }

    public function show(EmptyRequest $request, string $workspaceId, string $disk): DiskResource
    {
        return new DiskResource($this->authorizeDisk($request, $disk, 'settings.read'));
    }

    public function store(WriteDiskRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $this->authorization->authorize($request->actor(), 'settings.update', workspace());

        return $replay->run($request, fn () => (new DiskResource($this->disks->create(workspace(), $request->validated())))
            ->response()->setStatusCode(201));
    }

    public function update(WriteDiskRequest $request, string $workspaceId, string $disk): DiskResource
    {
        $this->authorizeDisk($request, $disk, 'settings.update');

        return new DiskResource($this->disks->update(workspace(), $disk, $request->validated()));
    }

    public function destroy(EmptyRequest $request, string $workspaceId, string $disk): Response
    {
        $this->authorizeDisk($request, $disk, 'settings.update');
        $this->disks->delete(workspace(), $disk);

        return response()->noContent();
    }

    public function test(EmptyRequest $request, string $workspaceId, string $disk): Response
    {
        $target = $this->authorizeDisk($request, $disk, 'settings.update');
        abort_unless($this->disks->test($target), 422, 'Connection failed.');

        return response()->noContent();
    }

    public function setDefault(EmptyRequest $request, string $workspaceId, string $disk): DiskResource
    {
        $this->authorizeDisk($request, $disk, 'settings.update');

        return new DiskResource($this->disks->setDefault(workspace(), $disk));
    }

    /** Conceal foreign disks before checking the applicable settings capability. */
    private function authorizeDisk(V1Request $request, string $id, string $action): WorkspaceDisk
    {
        $disk = $this->disks->query(workspace())->findOrFail($id);
        $this->authorization->authorize($request->actor(), $action, workspace(), ['disk_id' => $id]);

        return $disk;
    }
}
