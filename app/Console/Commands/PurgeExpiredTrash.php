<?php

namespace App\Console\Commands;

use App\Domain\Files\Application\WorkspaceFileTrash;
use App\Domain\Trash\Application\DefinitionTrash;
use App\Domain\Trash\Application\GovernedPurge;
use App\Domain\Trash\Application\TrashPolicy;
use App\Models\DataTable;
use App\Models\Routine;
use App\Models\Workspace;
use Illuminate\Console\Command;
use Throwable;

/**
 * Sweep expired trash in workspaces where the preset permits automatic purge.
 * The domain services recheck expiry and the preset before applying a purge.
 */
final class PurgeExpiredTrash extends Command
{
    protected $signature = 'trash:purge-expired';

    protected $description = 'Purge workspace trash past its retention window where policy allows';

    public function handle(TrashPolicy $policy, WorkspaceFileTrash $files, DefinitionTrash $definitions, GovernedPurge $purges): int
    {
        $purges->expireOverdueApprovals();
        $failed = false;
        $cutoff = now()->subDays(TrashPolicy::RETENTION_DAYS);
        foreach (Workspace::query()->lazyById() as $workspace) {
            // Approval-gated trash stays visible as expired, awaiting purge
            // approval. A human must select the exact batch to request.
            if (! $policy->allowsRetentionPurge($workspace)) {
                continue;
            }

            foreach ($files->query($workspace)->where('deleted_at', '<=', $cutoff)->lazyById() as $file) {
                try {
                    $files->purgeExpired($workspace, $file->id);
                } catch (Throwable $failure) {
                    report($failure);
                    $failed = true;
                }
            }

            foreach ([DataTable::class, Routine::class] as $model) {
                foreach ($definitions->query($workspace, $model)->where('deleted_at', '<=', $cutoff)->lazyById() as $definition) {
                    $definitions->purgeExpired($workspace, $model, $definition->id);
                }
            }
        }

        return $failed ? self::FAILURE : self::SUCCESS;
    }
}
