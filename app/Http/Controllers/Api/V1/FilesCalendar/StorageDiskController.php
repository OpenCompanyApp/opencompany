<?php

namespace App\Http\Controllers\Api\V1\FilesCalendar;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Files\Application\ManageWorkspaceDisks;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\FilesCalendar\StorageDiskRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\FilesCalendar\StorageDiskResource;
use App\Models\WorkspaceDisk;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** File picker disk metadata and settings-authorized disk administration. */
class StorageDiskController
{
    public function __construct(private ManageWorkspaceDisks $disks, private AuthorizationService $authorization) {}

    public function index(CursorRequest $request): CursorResourceCollection
    {
        $page = WorkspaceDisk::forWorkspace()->withCount('files')->orderBy('id')->cursorPaginate($request->limit(), cursor: $request->cursor([
            'id' => fn ($id) => is_string($id) && $id !== '' && strlen($id) <= 255,
        ]));

        return new CursorResourceCollection($page, StorageDiskResource::class);
    }

    public function show(EmptyRequest $request, string $workspace, string $disk): StorageDiskResource
    {
        return new StorageDiskResource($this->disks->find(workspace(), $disk));
    }

    /** Authorize before replaying or committing a create. Receipts contain only the disk summary. */
    public function store(StorageDiskRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $this->authorize($request);
        $fields = $request->fields();

        return $replay->run($request, function () use ($fields): JsonResponse {
            $disk = $this->disks->create(workspace(), $fields['name'], $fields['driver'], $fields['config'] ?? null);

            return (new StorageDiskResource($disk))->response()->setStatusCode(201);
        });
    }

    public function update(StorageDiskRequest $request, string $workspace, string $disk): StorageDiskResource
    {
        $model = $this->disks->find(workspace(), $disk);
        $this->authorize($request);

        return new StorageDiskResource($this->disks->update($model, $request->fields()));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $disk): Response
    {
        $model = $this->disks->find(workspace(), $disk);
        $this->authorize($request);
        $this->disks->delete($model);

        return response()->noContent();
    }

    public function makeDefault(EmptyRequest $request, string $workspace, string $disk): Response
    {
        $model = $this->disks->find(workspace(), $disk);
        $this->authorize($request);
        $this->disks->setDefault($model);

        return response()->noContent();
    }

    public function testConnection(EmptyRequest $request, string $workspace, string $disk): Response
    {
        $model = $this->disks->find(workspace(), $disk);
        $this->authorize($request);
        $this->disks->testConnection($model);

        return response()->noContent();
    }

    private function authorize(V1Request $request): void
    {
        $this->authorization->authorize($request->actor(), 'settings.update', workspace());
    }
}
