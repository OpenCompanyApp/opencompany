<?php

namespace App\Http\Resources\V1\Account;

use App\Http\Resources\V1\V1Resource;
use DateTimeInterface;
use Illuminate\Contracts\Support\Arrayable;
use Illuminate\Http\Request;
use Illuminate\Support\Arr;

/** Projects bounded Mini App panels onto the documented v1 fields. */
class TelegramPanelResource extends V1Resource
{
    /** Top-level projection by discriminator. Provider logs and unused legacy fields stay internal. */
    private const FIELDS = [
        'identity' => ['workspace', 'user', 'telegram'],
        'settings' => ['health_status', 'conversations', 'linked_identities_count', 'linked_identities', 'recent_lanes', 'available_agents', 'diagnostics'],
        'approval_list' => ['pending_count', 'items', 'web_url'],
        'approval_detail' => ['id', 'title', 'description', 'status', 'requester', 'responded_by', 'responded_at', 'amount', 'tool', 'arguments', 'audit_id', 'web_url', 'actions'],
        'task_list' => ['active_count', 'pending_count', 'failed_count', 'items'],
        'task_detail' => ['id', 'title', 'description', 'status', 'priority', 'agent', 'requester', 'channel', 'source', 'created_at', 'started_at', 'completed_at', 'elapsed_seconds', 'web_url', 'step_counts', 'current_step', 'steps', 'actions'],
        'file_list' => ['total_count', 'items'],
        'file_detail' => ['id', 'name', 'path', 'is_folder', 'mime_type', 'size', 'previewable', 'source'],
        'document_list' => ['total_count', 'folder_count', 'items'],
        'document_detail' => ['id', 'title', 'is_folder', 'is_system', 'parent', 'author', 'content_format', 'content_excerpt', 'children_count', 'attachments_count', 'comments_count', 'updated_at', 'web_url', 'actions'],
        'routine_list' => ['active_count', 'failed_count', 'items'],
        'routine_detail' => ['id', 'name', 'description', 'agent', 'kind', 'version', 'notify', 'is_active', 'cron_expression', 'timezone', 'last_run_at', 'next_run_at', 'run_count', 'consecutive_failures', 'last_error', 'web_url', 'actions', 'recent_runs'],
        'notifications' => ['enabled_count', 'items'],
    ];

    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $panel = $this->resource;
        $type = $panel['type'];
        $fields = $this->normalize(Arr::only($panel, self::FIELDS[$type]));

        if ($type === 'settings') {
            $fields = $this->settings($fields, $panel);
        }
        if ($type === 'approval_detail') {
            $fields['arguments'] = (object) $fields['arguments'];
        }
        if ($type === 'task_detail') {
            $fields['current_step'] = $fields['current_step'] === null ? null : $this->step($fields['current_step']);
            $fields['steps'] = array_map($this->step(...), $fields['steps']);
        }
        if ($type === 'notifications') {
            $fields['items'] = array_map(function (array $item): array {
                $filters = $item['filters'];
                unset($item['filters']);

                return $item + [
                    'mode' => match ($filters['mode'] ?? null) {
                        'digest-only' => 'digest_only',
                        default => $filters['mode'] ?? null,
                    },
                    'time' => $filters['time'] ?? null,
                ];
            }, $fields['items']);
        }

        return ['type' => $type] + $fields;
    }

    /**
     * Settings requires status summaries and action targets, without raw provider payloads.
     *
     * @param  array<string, mixed>  $fields
     * @param  array{operations_logs: array<string, mixed>, operations: array<string, mixed>, repair_candidates: array<string, mixed>}  $panel
     * @return array<string, mixed>
     */
    private function settings(array $fields, array $panel): array
    {
        $logs = $this->normalize($panel['operations_logs']);
        $candidates = $panel['repair_candidates'];
        $mapFields = fn (array $rows, array $keys) => array_map(fn (array $row) => Arr::only($row, $keys), $rows);
        $fields['recent_lanes'] = $mapFields($fields['recent_lanes'], [
            'id', 'chat_id', 'chat_type', 'topic_id', 'title', 'mode', 'observed_context_enabled', 'channel', 'default_agent',
        ]);

        return $fields + [
            'operations' => Arr::only($panel['operations'], ['receipts_24h', 'failed_deliveries_24h']),
            'operations_logs' => [
                'receipts' => $mapFields($logs['receipts'], ['id', 'update_id', 'update_type', 'status', 'retry_count', 'error_message']),
                'deliveries' => $mapFields($logs['deliveries'], ['id', 'chat_id', 'topic_id', 'status', 'method', 'renderer_version', 'provider_error_message']),
            ],
            'repair_counts' => [
                'expired' => count($candidates['expired_open_interactions']),
                'orphaned' => count($candidates['orphaned_conversations']),
                'drifted' => count($candidates['broken_conversation_mappings']),
                'webhook' => (int) ($candidates['stale_health_profile'] ?? false),
            ],
        ];
    }

    /**
     * @param  array<string, mixed>  $step
     * @return array<string, mixed>
     */
    private function step(array $step): array
    {
        return Arr::except($step, ['metadata']);
    }

    /**
     * @template TKey of array-key
     *
     * @param  array<TKey, mixed>  $fields
     * @return array<TKey, mixed>
     */
    private function normalize(array $fields): array
    {
        foreach ($fields as $key => $value) {
            $fields[$key] = match (true) {
                $value instanceof DateTimeInterface => self::timestamp($value),
                $value instanceof Arrayable => $this->normalize($value->toArray()),
                is_array($value) => $this->normalize($value),
                $value !== null && ($key === 'id' || str_ends_with((string) $key, '_id')) => (string) $value,
                default => $value,
            };
        }

        return $fields;
    }
}
