<?php

namespace App\Domain\Settings\Application;

use App\Models\AgentRunRecord;
use App\Models\ConversationSummary;
use App\Models\DocumentChunk;
use App\Models\EmbeddingCache;
use App\Models\McpServer;
use App\Models\Routine;
use App\Models\User;
use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Str;

/** Collects tenant health for an authorized reader, with opt-in platform log access. */
class WorkspaceDiagnostics
{
    /**
     * The caller must separately authorize platform logs, which span all workspaces.
     *
     * @return array<string, mixed>
     */
    public function snapshot(bool $platform): array
    {
        return [
            'compaction' => $this->getCompactionHealth(),
            'embedding' => $this->getEmbeddingHealth(),
            'queue' => $this->getQueueHealth(),
            'routines' => $this->getRoutineHealth(),
            'mcp_servers' => $this->getMcpHealth(),
            'agents' => $this->getAgentHealth(),
            'logs' => $platform ? $this->getRecentLogs() : [],
            'logs_scope' => $platform ? 'platform' : 'hidden',
        ];
    }

    /** @return array<string, mixed> */
    private function getCompactionHealth(): array
    {
        $summaries = ConversationSummary::forWorkspace();
        $count = $summaries->count();
        $latest = $summaries->max('updated_at');
        $avgCompression = $count > 0
            ? $summaries->where('tokens_before', '>', 0)
                ->selectRaw('AVG(1.0 - (tokens_after * 1.0 / tokens_before)) * 100 as ratio')
                ->value('ratio')
            : null;

        return [
            'summary_count' => $count,
            'latest_at' => $latest,
            'avg_compression_pct' => $avgCompression ? round((float) $avgCompression, 1) : null,
        ];
    }

    /** @return array<string, mixed> */
    private function getEmbeddingHealth(): array
    {
        $chunks = DocumentChunk::forWorkspace();
        $total = $chunks->count();
        $indexed = DocumentChunk::forWorkspace()->whereNotNull('embedding')->count();
        $cacheCount = EmbeddingCache::forWorkspace()->count();

        return [
            'total_chunks' => $total,
            'indexed_chunks' => $indexed,
            'unindexed_chunks' => $total - $indexed,
            'cache_entries' => $cacheCount,
        ];
    }

    /** @return array<string, mixed> */
    private function getQueueHealth(): array
    {
        $runs = AgentRunRecord::forWorkspace()->get();
        $open = $runs->whereIn('status', [
            AgentRunRecord::STATUS_QUEUED,
            AgentRunRecord::STATUS_RUNNING,
            AgentRunRecord::STATUS_RETRYING,
            AgentRunRecord::STATUS_WAITING,
        ]);
        $failed = $runs
            ->where('status', AgentRunRecord::STATUS_FAILED)
            ->filter(fn (AgentRunRecord $run) => empty($run->metadata['operator_dismissed_at']));
        $recentFailures = $failed
            ->sortByDesc('finished_at')
            ->take(5)
            ->map(fn (AgentRunRecord $run) => [
                'uuid' => $run->id,
                'job' => $run->kind,
                'queue' => 'default',
                'exception' => Str::limit((string) $run->last_error, 300),
                'failed_at' => $run->finished_at,
                'task_id' => $run->task_id,
                'attempts' => $run->attempt_count,
            ])->values()->all();

        return [
            'pending_jobs' => $open->count(),
            'failed_jobs' => $failed->count(),
            'recent_failures' => $recentFailures,
            'running_jobs' => $open->where('status', AgentRunRecord::STATUS_RUNNING)->count(),
            'oldest_open_at' => $open->min('created_at'),
            'worker_heartbeat' => Cache::get('agent-runtime:queue-worker-heartbeat'),
        ];
    }

    /** @return array<string, mixed> */
    private function getRoutineHealth(): array
    {
        $routines = Routine::forWorkspace()->get([
            'id', 'name', 'is_active', 'last_run_at', 'next_run_at',
            'run_count', 'consecutive_failures', 'last_result',
        ]);

        return [
            'total' => $routines->count(),
            'active' => $routines->where('is_active', true)->count(),
            'failing' => $routines->where('consecutive_failures', '>', 0)->count(),
            'items' => $routines->map(fn ($a) => [
                'name' => $a->name,
                'is_active' => $a->is_active,
                'last_run_at' => $a->last_run_at?->toIso8601String(),
                'next_run_at' => $a->next_run_at?->toIso8601String(),
                'run_count' => $a->run_count,
                'consecutive_failures' => $a->consecutive_failures,
                'last_error' => $a->last_result['error'] ?? null,
            ])->values()->all(),
        ];
    }

    /** @return array<string, mixed> */
    private function getMcpHealth(): array
    {
        $servers = McpServer::forWorkspace()->get();

        return [
            'total' => $servers->count(),
            'enabled' => $servers->where('enabled', true)->count(),
            'stale' => $servers->filter->isToolDiscoveryStale()->count(),
            'items' => $servers->map(fn ($s) => [
                'name' => $s->name,
                'enabled' => $s->enabled,
                'tool_count' => count($s->discovered_tools ?? []),
                'tools_discovered_at' => $s->tools_discovered_at?->toIso8601String(),
                'is_stale' => $s->isToolDiscoveryStale(),
            ])->values()->all(),
        ];
    }

    /** @return array<string, mixed> */
    private function getAgentHealth(): array
    {
        $agents = User::where('type', 'agent')
            ->where('workspace_id', workspace()->id)
            ->get(['id', 'name', 'status', 'updated_at']);

        return [
            'total' => $agents->count(),
            'items' => $agents->map(fn ($a) => [
                'name' => $a->name,
                'status' => $a->status,
                'last_active' => $a->updated_at?->toIso8601String(),
            ])->values()->all(),
        ];
    }

    /** @return list<array{level: string, message: string, timestamp: string}> */
    private function getRecentLogs(): array
    {
        $logFile = storage_path('logs/laravel.log');

        if (! file_exists($logFile)) {
            return [];
        }

        // Read last ~64KB to get recent entries
        $handle = fopen($logFile, 'r');
        if (! $handle) {
            return [];
        }

        $fileSize = filesize($logFile);
        $readSize = min($fileSize, 65536);
        fseek($handle, -$readSize, SEEK_END);
        $tail = fread($handle, $readSize);
        fclose($handle);

        if (! $tail) {
            return [];
        }

        $entries = [];
        // Match Laravel log lines: [YYYY-MM-DD HH:MM:SS] environment.LEVEL: message
        preg_match_all(
            '/\[(\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}[^\]]*)\]\s+\w+\.(ERROR|WARNING|CRITICAL|EMERGENCY):\s+(.+?)(?=\n\[|\z)/s',
            $tail,
            $matches,
            PREG_SET_ORDER
        );

        foreach (array_slice($matches, -30) as $match) {
            $entries[] = [
                'timestamp' => trim($match[1]),
                'level' => $match[2],
                'message' => Str::limit(trim($match[3]), 500),
            ];
        }

        return array_reverse($entries);
    }
}
