<?php

namespace App\Domain\Files\Application;

use App\Models\Workspace;
use App\Models\WorkspaceDisk;
use App\Models\WorkspaceFile;
use App\Services\FileSystemService;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Support\Facades\DB;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/** Workspace file metadata and hierarchy operations shared by HTTP adapters. */
class ManageWorkspaceFiles
{
    public function __construct(private FileSystemService $storage) {}

    /** Tenant-scoped metadata lookup, optionally restricted to folders or downloadable files. */
    public function find(Workspace $workspace, string $id, ?bool $folder = null): WorkspaceFile
    {
        abort_unless($id !== '' && strlen($id) <= 255, 404);

        return WorkspaceFile::forWorkspace($workspace)
            ->when($folder !== null, fn (Builder $query) => $query->where('is_folder', $folder))
            ->findOrFail($id);
    }

    /**
     * Filter metadata before pagination. Folder browsing only accesses immediate children.
     *
     * @param  array<string, mixed>  $filters  Validated display filters and optional folder or disk IDs.
     * @return Builder<WorkspaceFile>
     */
    public function query(Workspace $workspace, array $filters): Builder
    {
        $folder = $filters['folder_id'] ?? null;
        $disk = $filters['disk_id'] ?? null;
        $kind = $filters['kind'] ?? null;
        $search = $filters['search'] ?? null;
        $mime = $filters['mime_type'] ?? null;

        $this->checkDestination($workspace, $folder, $disk);

        return WorkspaceFile::forWorkspace($workspace)
            ->when(($filters['scope'] ?? 'directory') === 'directory', fn (Builder $q) => $q->where('parent_id', $folder))
            ->when($disk !== null, fn (Builder $q) => $q->where('workspace_disk_id', $disk))
            ->when($kind !== null, fn (Builder $q) => $q->where('is_folder', $kind === 'folder'))
            ->when($search !== null, fn (Builder $q) => $q->where(fn (Builder $q) => $q
                ->where('name', 'like', "%{$search}%")->orWhere('description', 'like', "%{$search}%")))
            ->when($mime !== null, fn (Builder $q) => $q->where('mime_type', 'like', "{$mime}%"))
            ->with('owner')
            ->withCount(['children' => fn (Builder $q) => $q->where($q->qualifyColumn('workspace_id'), $workspace->id)]);
    }

    /** Verify both optional path selectors before allowing storage operations. */
    public function checkDestination(Workspace $workspace, ?string $folder, ?string $disk): void
    {
        if ($folder !== null) {
            $this->find($workspace, $folder, true);
        }
        if ($disk !== null) {
            WorkspaceDisk::forWorkspace($workspace)->findOrFail($disk);
        }
    }

    /**
     * Move, rename and edit in one transaction. Serialize hierarchy changes
     * per workspace so concurrent moves cannot introduce cycles.
     *
     * @param  array<string, mixed>  $fields  Validated metadata fields.
     */
    public function update(WorkspaceFile $file, array $fields): WorkspaceFile
    {
        return DB::transaction(function () use ($file, $fields) {
            $workspace = Workspace::query()->lockForUpdate()->findOrFail($file->workspace_id);
            $file = $this->find($workspace, $file->id);
            $parentId = array_key_exists('folder_id', $fields) ? $fields['folder_id'] : $file->parent_id;

            if ($parentId !== null) {
                $ancestor = $this->find($workspace, $parentId, true);
                $seen = [$file->id => true];
                while ($ancestor !== null) {
                    if (isset($seen[$ancestor->id])) {
                        throw ValidationException::withMessages(['folder_id' => 'A folder cannot contain itself.']);
                    }
                    $seen[$ancestor->id] = true;
                    $ancestor = $ancestor->parent_id === null ? null : $this->find($workspace, $ancestor->parent_id, true);
                }
            }

            try {
                if (array_key_exists('description', $fields)) {
                    $file->description = $fields['description'];
                }

                return $this->storage->moveFile($file, $parentId, $fields['name'] ?? null);
            } catch (UniqueConstraintViolationException $error) {
                throw new ConflictHttpException('An item with that name already exists in this folder.', $error);
            }
        });
    }

    /** Read private storage bytes only after the caller has authorized the metadata. */
    public function contents(WorkspaceFile $file): string
    {
        return $this->storage->readFileContents($file) ?? abort(404);
    }
}
