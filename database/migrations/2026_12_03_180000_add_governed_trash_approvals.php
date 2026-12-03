<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Support\Facades\DB;

return new class extends Migration
{
    public function up(): void
    {
        if (DB::getDriverName() === 'pgsql') {
            DB::statement('ALTER TABLE approval_requests DROP CONSTRAINT approval_requests_type_check');
            DB::statement("ALTER TABLE approval_requests ADD CONSTRAINT approval_requests_type_check CHECK (type IN ('budget', 'action', 'spawn', 'access', 'purge', 'trash'))");
        }

        // Keep still-valid approval creation and purge receipts conforming
        // across a rolling deploy. Their immutable original status and decision
        // snapshot are preserved, even if the request has since been answered.
        $receipts = DB::table('work_request_replays')->whereIn('status', [201, 202])
            ->where('encrypted_body', false)->where('expires_at', '>', now());
        foreach ($receipts->lazyById(100, 'scope_hash') as $receipt) {
            $body = json_decode($receipt->body, true);
            $approval = $body['approval'] ?? $body;
            if (! is_array($approval) || ! array_key_exists('purge', $approval)
                || ! array_key_exists('can_resolve', $approval) || isset($approval['required_approvals'])) {
                continue;
            }

            // Before this change, successful creation and purge receipts
            // could contain pending approvals or an interrupted approved purge.
            $approval['required_approvals'] = 1;
            $approval['decisions'] = [];
            if (in_array($approval['status'], ['approved', 'rejected'], true)
                && isset($approval['responder'], $approval['responded_at'])) {
                $approval['decisions'][] = [
                    'actor' => array_intersect_key($approval['responder'], array_flip(['id', 'type', 'name', 'avatar_url'])),
                    'decision' => $approval['status'],
                    'decided_at' => $approval['responded_at'],
                ];
            }
            $approval['trash'] = null;
            $updated = isset($body['approval']) ? array_replace($body, ['approval' => $approval]) : $approval;

            DB::table('work_request_replays')->where('scope_hash', $receipt->scope_hash)->where('body', $receipt->body)
                ->update(['body' => json_encode($updated, JSON_THROW_ON_ERROR)]);
        }
    }

    public function down(): void
    {
        DB::table('approval_requests')->where('type', 'trash')->delete();
        if (DB::getDriverName() === 'pgsql') {
            DB::statement('ALTER TABLE approval_requests DROP CONSTRAINT approval_requests_type_check');
            DB::statement("ALTER TABLE approval_requests ADD CONSTRAINT approval_requests_type_check CHECK (type IN ('budget', 'action', 'spawn', 'access', 'purge'))");
        }
    }
};
