<?php

namespace App\Http\Resources\V1\WorkspaceAdmin;

use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Exposes the stored redacted ledger facts, including the fields used for chain verification. */
class LedgerEntryResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $entry = $this->resource;

        return [
            'id' => (string) $entry->id,
            'workspace_id' => (string) $entry->workspace_id,
            'sequence' => $entry->sequence,
            'kind' => $entry->kind,
            'action' => $entry->action,
            'effect' => $entry->effect,
            'reason_code' => $entry->reason_code,
            'reason' => $entry->reason,
            'actor_type' => $entry->actor_type,
            'actor_id' => $entry->actor_id,
            'on_behalf_of_id' => $entry->on_behalf_of_id,
            'resource_type' => $entry->resource_type,
            'resource_id' => $entry->resource_id,
            'policy_version' => $entry->policy_version,
            'policy_hash' => $entry->policy_hash,
            'correlation_id' => $entry->correlation_id,
            'run_id' => $entry->run_id,
            'details' => $entry->details === null ? null : (object) $entry->details,
            'trace' => $entry->trace,
            'occurred_at' => self::timestamp($entry->occurred_at),
            'prev_hash' => $entry->prev_hash,
            'entry_hash' => $entry->entry_hash,
        ];
    }
}
