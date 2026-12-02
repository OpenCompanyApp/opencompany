<?php

namespace App\Http\Controllers\Api\V1\FilesCalendar;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Files\Application\ManageWorkspaceFiles;
use App\Domain\Files\Application\WorkspaceFileTrash;
use App\Domain\Trash\Application\PurgeArea;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Api\V1\PurgeResponse;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\FilesCalendar\CopyFileRequest;
use App\Http\Requests\V1\FilesCalendar\CreateFolderRequest;
use App\Http\Requests\V1\FilesCalendar\ListFilesRequest;
use App\Http\Requests\V1\FilesCalendar\UpdateFileRequest;
use App\Http\Requests\V1\FilesCalendar\UploadFileRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\FilesCalendar\DownloadUrlResource;
use App\Http\Resources\V1\FilesCalendar\FileResource;
use App\Http\Resources\V1\Trash\TrashEntryResource;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use App\Services\FileSystemService;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Facades\URL;
use Illuminate\Support\Str;
use Symfony\Component\HttpFoundation\StreamedResponse;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/** Authenticated metadata and binary transport for files in the resolved workspace. */
class FileController
{
    public function __construct(
        private ManageWorkspaceFiles $files,
        private FileSystemService $storage,
        private AuthorizationService $authorization,
    ) {}

    public function index(ListFilesRequest $request): CursorResourceCollection
    {
        $page = $this->files->query(workspace(), $request->validated())
            ->orderBy('id')
            ->cursorPaginate($request->limit(), cursor: $request->cursor(['id' => fn ($id) => is_string($id) && $id !== '' && strlen($id) <= 255]));

        return new CursorResourceCollection($page, FileResource::class);
    }

    public function store(UploadFileRequest $request): JsonResponse
    {
        $folder = $request->validated('folder_id');
        $disk = $request->validated('disk_id');
        $this->files->checkDestination(workspace(), $folder, $disk);

        return app(IdempotentReplay::class)->run($request, function () use ($request, $folder, $disk): JsonResponse {
            try {
                $file = $this->storage->uploadFile(workspace()->id, $folder, $request->validated('file'), $request->actor()->id, $disk);
            } catch (UniqueConstraintViolationException $error) {
                throw new ConflictHttpException('An item with that name already exists in this folder.', $error);
            }

            return (new FileResource($file))->response()->setStatusCode(201);
        });
    }

    public function createFolder(CreateFolderRequest $request): JsonResponse
    {
        $folder = $request->validated('folder_id');
        $disk = $request->validated('disk_id');
        $this->files->checkDestination(workspace(), $folder, $disk);

        return app(IdempotentReplay::class)->run($request, function () use ($request, $folder, $disk): JsonResponse {
            try {
                $file = $this->storage->createFolder(workspace()->id, $folder, $request->validated('name'), $request->actor()->id, $disk);
            } catch (UniqueConstraintViolationException $error) {
                throw new ConflictHttpException('An item with that name already exists in this folder.', $error);
            }

            return (new FileResource($file))->response()->setStatusCode(201);
        });
    }

    public function show(EmptyRequest $request, string $workspace, string $file): FileResource
    {
        return new FileResource($this->files->find(workspace(), $file));
    }

    public function update(UpdateFileRequest $request, string $workspace, string $file): FileResource
    {
        return new FileResource($this->files->update($this->files->find(workspace(), $file), $request->validated()));
    }

    /** Deletes bytes as well as metadata, retaining the existing file manager purge semantics. */
    public function destroy(EmptyRequest $request, string $workspace, string $file, WorkspaceFileTrash $trash): Response
    {
        $trash->delete($request->actor(), workspace(), $file);

        return response()->noContent();
    }

    public function trash(CursorRequest $request, WorkspaceFileTrash $trash): CursorResourceCollection
    {
        $this->authorization->authorize($request->actor(), 'workspace.read', workspace());
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && $id !== '' && strlen($id) <= 255]);
        $page = $trash->query(workspace())->orderBy('id')
            ->with(TrashEntryResource::approvalRelation(workspace()))
            ->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, TrashEntryResource::class);
    }

    public function restore(EmptyRequest $request, string $workspace, string $file, WorkspaceFileTrash $trash): Response
    {
        $trash->restore($request->actor(), workspace(), $file);

        return response()->noContent();
    }

    public function purge(EmptyRequest $request, string $workspace, string $file, PurgeResponse $purge): Response|JsonResponse
    {
        return $purge->run($request, PurgeArea::Files, $file);
    }

    public function copy(CopyFileRequest $request, string $workspace, string $file): JsonResponse
    {
        $source = $this->files->find(workspace(), $file, false);
        $folder = $request->validated('folder_id');
        $this->files->checkDestination(workspace(), $folder, null);

        return app(IdempotentReplay::class)->run($request, function () use ($request, $folder, $source): JsonResponse {
            try {
                $copy = $this->storage->copyFile($source, $folder, $request->validated('name'));
            } catch (UniqueConstraintViolationException $error) {
                throw new ConflictHttpException('An item with that name already exists in this folder.', $error);
            }

            return (new FileResource($copy))->response()->setStatusCode(201);
        });
    }

    public function download(EmptyRequest $request, string $workspace, string $file): StreamedResponse
    {
        $model = $this->files->find(workspace(), $file, false);
        $this->authorization->authorize($request->actor(), 'workspace.read', workspace());

        return $this->attachment($model, $this->files->contents($model));
    }

    /** Mint a capability for the exact bytes authorized today. Keep it out of caches. */
    public function downloadUrl(EmptyRequest $request, string $workspace, string $file): JsonResponse
    {
        $model = $this->files->find(workspace(), $file, false);
        $this->authorization->authorize($request->actor(), 'workspace.read', workspace());
        $expiry = now()->addMinutes(5);
        $url = URL::temporarySignedRoute('api.v1.files.signed-download', $expiry, [
            'tenant' => $workspace,
            'file' => $file,
            'version' => hash('sha256', $this->files->contents($model)),
        ]);

        return (new DownloadUrlResource(['url' => $url, 'expires_at' => $expiry]))
            ->response()->header('Cache-Control', 'no-store');
    }

    /** Signature middleware establishes access before any file lookup. */
    public function signedDownload(EmptyRequest $request, string $tenant, string $file, string $version): StreamedResponse
    {
        abort_unless(Str::isUuid($tenant), 404);
        $model = $this->files->find(Workspace::query()->findOrFail($tenant), $file, false);
        $bytes = $this->files->contents($model);
        abort_unless(hash_equals($version, hash('sha256', $bytes)), 404);

        return $this->attachment($model, $bytes);
    }

    private function attachment(WorkspaceFile $file, string $bytes): StreamedResponse
    {
        return response()->streamDownload(static function () use ($bytes) {
            echo $bytes;
        }, str_replace(['/', '\\'], '_', $file->name), [
            'Content-Type' => $file->mime_type ?? 'application/octet-stream',
            'Content-Length' => strlen($bytes),
            'Cache-Control' => 'private, no-store',
            'X-Content-Type-Options' => 'nosniff',
        ]);
    }
}
