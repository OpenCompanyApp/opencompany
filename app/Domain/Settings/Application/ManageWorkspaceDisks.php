<?php

namespace App\Domain\Settings\Application;

use App\Models\Workspace;
use App\Models\WorkspaceDisk;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;
use Throwable;

/**
 * Manages disk records after the caller authorizes storage administration.
 * Disk credentials remain encrypted and are used only to construct the filesystem.
 */
class ManageWorkspaceDisks
{
    /** @return Builder<WorkspaceDisk> */
    public function query(Workspace $workspace): Builder
    {
        return WorkspaceDisk::forWorkspace($workspace);
    }

    /**
     * Creates the disk and assigns a default only if this is the first disk.
     *
     * @param  array<string, mixed>  $data  Validated disk metadata and secret configuration.
     */
    public function create(Workspace $workspace, array $data): WorkspaceDisk
    {
        return $this->mutate($workspace, function () use ($workspace, $data): WorkspaceDisk {
            $this->checkName($workspace, $data['name']);
            $required = match ($data['driver']) {
                's3' => ['key', 'secret', 'region', 'bucket'],
                'sftp' => ['host', 'username'],
                default => [],
            };
            $missing = array_diff($required, array_keys(array_filter($data['config'] ?? [])));
            abort_if($missing !== [], 422, 'Missing disk configuration: '.implode(', ', $missing));

            return WorkspaceDisk::create([
                'id' => Str::uuid()->toString(),
                'workspace_id' => $workspace->id,
                'name' => $data['name'],
                'driver' => $data['driver'],
                'config' => $data['config'] ?? null,
                'is_default' => ! $this->query($workspace)->exists(),
                'enabled' => true,
            ]);
        });
    }

    /**
     * Merges configuration. A legacy credential mask means keep the existing value.
     *
     * @param  array<string, mixed>  $data  Validated disk metadata and configuration patch.
     */
    public function update(Workspace $workspace, string $id, array $data): WorkspaceDisk
    {
        return $this->mutate($workspace, function () use ($workspace, $id, $data): WorkspaceDisk {
            $disk = $this->query($workspace)->findOrFail($id);
            if (isset($data['name'])) {
                $this->checkName($workspace, $data['name'], $id);
                $disk->name = $data['name'];
            }
            if (isset($data['config'])) {
                /** @var array<string, mixed> $patch */
                $patch = $data['config'];
                $updates = array_filter($patch, static fn ($value) => ! is_string($value) || ! str_contains($value, '****'));
                $disk->config = array_replace($disk->config ?? [], $updates);
            }
            if (array_key_exists('enabled', $data)) {
                if (! $data['enabled'] && $disk->is_default) {
                    throw new ConflictHttpException('Cannot disable the default disk.');
                }
                $disk->enabled = $data['enabled'];
            }
            $disk->save();

            return $disk;
        });
    }

    /** Deletes disk metadata only when it is safe to remove the storage reference. */
    public function delete(Workspace $workspace, string $id): void
    {
        $this->mutate($workspace, function () use ($workspace, $id): void {
            $disk = $this->query($workspace)->lockForUpdate()->findOrFail($id);
            if ($disk->is_default) {
                throw new ConflictHttpException('Cannot delete the default disk. Set another disk as default first.');
            }
            if ($disk->files()->exists()) {
                throw new ConflictHttpException('The disk still has files. Move or delete them first.');
            }
            $disk->delete();
        });
    }

    /** Switches the default atomically so concurrent requests cannot leave two default disks. */
    public function setDefault(Workspace $workspace, string $id): WorkspaceDisk
    {
        return $this->mutate($workspace, function () use ($workspace, $id): WorkspaceDisk {
            $disk = $this->query($workspace)->findOrFail($id);
            if (! $disk->enabled) {
                throw new ConflictHttpException('Cannot set a disabled disk as default.');
            }
            $this->query($workspace)->where('is_default', true)->whereKeyNot($id)->update(['is_default' => false]);
            $disk->update(['is_default' => true]);

            return $disk;
        });
    }

    /** Tests an authorized disk with a listing operation. Adapter errors may carry credentials. */
    public function test(WorkspaceDisk $disk): bool
    {
        try {
            $disk->buildFilesystem()->directories('/');

            return true;
        } catch (Throwable) {
            return false;
        }
    }

    /** Serialize the storage invariant per workspace, without a lock during remote I/O. */
    private function mutate(Workspace $workspace, callable $operation): mixed
    {
        return DB::transaction(function () use ($workspace, $operation): mixed {
            Workspace::query()->lockForUpdate()->findOrFail($workspace->id);

            return $operation();
        });
    }

    private function checkName(Workspace $workspace, string $name, ?string $except = null): void
    {
        if ($this->query($workspace)->where('name', $name)->when($except, fn ($query) => $query->whereKeyNot($except))->exists()) {
            throw new ConflictHttpException('A storage disk with this name already exists.');
        }
    }
}
