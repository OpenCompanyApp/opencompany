<?php

namespace App\Domain\Files\Application;

use App\Models\Workspace;
use App\Models\WorkspaceDisk;
use Closure;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;
use Throwable;

/** Workspace storage configuration. Credentials are write-only on the v1 API. */
class ManageWorkspaceDisks
{
    public function find(Workspace $workspace, string $id): WorkspaceDisk
    {
        return WorkspaceDisk::forWorkspace($workspace)->findOrFail($id);
    }

    /**
     * Serialize setting the default and changing disk eligibility within the workspace.
     *
     * @param  array<string, mixed>|null  $config  Driver options, including write-only credentials.
     */
    public function create(Workspace $workspace, string $name, string $driver, ?array $config): WorkspaceDisk
    {
        $config ??= [];
        $this->validateDriverConfig($driver, $config);

        return $this->change($workspace->id, fn () => WorkspaceDisk::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => $workspace->id,
            'name' => $name,
            'driver' => $driver,
            'config' => $config,
            'is_default' => ! WorkspaceDisk::forWorkspace($workspace)->exists(),
            'enabled' => true,
        ]));
    }

    /**
     * Update only submitted config keys. Old clients can echo masking placeholders.
     *
     * @param  array<string, mixed>  $fields  Metadata and write-only config to merge.
     */
    public function update(WorkspaceDisk $disk, array $fields): WorkspaceDisk
    {
        return $this->change($disk->workspace_id, function () use ($disk, $fields) {
            $disk->refresh();
            if (($fields['enabled'] ?? true) === false && $disk->is_default) {
                throw new ConflictHttpException('Cannot disable the default disk.');
            }

            if (isset($fields['config'])) {
                $config = $disk->config ?? [];
                foreach ($fields['config'] as $name => $value) {
                    if (! is_string($value) || ! str_contains($value, '****')) {
                        $config[$name] = $value;
                    }
                }
                $this->validateDriverConfig($disk->driver, $config);
                $fields['config'] = $config;
            }
            $disk->update($fields);

            return $disk;
        });
    }

    public function delete(WorkspaceDisk $disk): void
    {
        $this->change($disk->workspace_id, function () use ($disk) {
            $disk->refresh();
            if ($disk->is_default || $disk->files()->withTrashed()->exists()) {
                throw new ConflictHttpException('The default disk or a disk containing files cannot be removed.');
            }

            $disk->delete();
        });
    }

    public function setDefault(WorkspaceDisk $disk): WorkspaceDisk
    {
        return $this->change($disk->workspace_id, function () use ($disk) {
            $disk->refresh();
            if (! $disk->enabled) {
                throw new ConflictHttpException('Cannot set a disabled disk as default.');
            }

            WorkspaceDisk::where('workspace_id', $disk->workspace_id)->where('is_default', true)->update(['is_default' => false]);
            $disk->refresh()->update(['is_default' => true]);

            return $disk;
        });
    }

    /** Check root access, hiding driver and authentication details on failure. */
    public function testConnection(WorkspaceDisk $disk): void
    {
        try {
            $disk->buildFilesystem()->directories('/');
        } catch (Throwable) {
            throw ValidationException::withMessages(['disk' => 'Could not connect to this storage disk.']);
        }
    }

    /**
     * @template T
     *
     * @param  Closure(): T  $change
     * @return T
     */
    private function change(string $workspaceId, Closure $change): mixed
    {
        try {
            return DB::transaction(function () use ($workspaceId, $change) {
                Workspace::query()->lockForUpdate()->findOrFail($workspaceId);

                return $change();
            });
        } catch (UniqueConstraintViolationException $error) {
            throw new ConflictHttpException('A storage disk with that name already exists.', $error);
        }
    }

    /** @param array<string, mixed> $config */
    private function validateDriverConfig(string $driver, array $config): void
    {
        $required = match ($driver) {
            's3' => ['key', 'secret', 'region', 'bucket'],
            'sftp' => ['host', 'username'],
            default => [],
        };
        $missing = array_diff($required, array_keys(array_filter($config)));
        if ($missing !== []) {
            throw ValidationException::withMessages(['config' => 'Missing storage configuration: '.implode(', ', $missing).'.']);
        }
    }
}
