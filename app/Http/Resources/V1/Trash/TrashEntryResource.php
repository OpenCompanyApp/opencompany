<?php

namespace App\Http\Resources\V1\Trash;

use App\Domain\Trash\Application\TrashPolicy;
use App\Http\Resources\V1\V1Resource;
use App\Models\DataTable;
use App\Models\Routine;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use Illuminate\Database\Eloquent\Relations\BelongsTo;
use Illuminate\Http\Request;

/** Minimal trash metadata. Content and download capabilities remain private. */
final class TrashEntryResource extends V1Resource
{
    /** @return array<string, callable> Load only the workspace's linked approval. */
    public static function approvalRelation(Workspace $workspace): array
    {
        return ['purgeApproval' => fn (BelongsTo $query) => $query->where('workspace_id', $workspace->id)];
    }

    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DataTable|Routine|WorkspaceFile $record */
        $record = $this->resource;
        $approval = $record->purgeApproval;
        $status = $approval?->effectiveStatus();
        $purgeInProgress = $record instanceof WorkspaceFile && $record->purge_started_at !== null;
        $awaitsApproval = ! $purgeInProgress && $record->deleted_at->lte(now()->subDays(TrashPolicy::RETENTION_DAYS))
            && ! app(TrashPolicy::class)->allowsRetentionPurge(workspace());

        return [
            'id' => (string) $record->id,
            'name' => $record instanceof WorkspaceFile ? ($record->metadata['trash']['original_name'] ?? $record->name) : $record->name,
            'deleted_at' => self::timestamp($record->deleted_at),
            'purge_in_progress' => $purgeInProgress,
            'expired_awaiting_purge_approval' => $awaitsApproval,
            'purge_approval_id' => $approval !== null && ($status === 'pending' || ($status === 'approved' && $approval->purge_completed_at === null))
                ? $approval->id
                : null,
        ];
    }
}
