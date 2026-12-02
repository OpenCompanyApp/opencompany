<?php

namespace App\Models;

use App\Domain\Work\Application\TaskTrace;
use App\Models\Concerns\BelongsToWorkspace;
use Carbon\Carbon;
use Database\Factories\TaskFactory;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Illuminate\Database\Eloquent\Relations\HasOne;
use Illuminate\Support\Str;

/**
 * Durable unit of work for agent execution and human-visible task history.
 *
 * Tasks are not kanban list cards; ListItem owns that product surface. Runtime
 * jobs use Task to track chat requests, routine runs, delegation subtasks,
 * status transitions, runtime context snapshots, and token/accounting metadata.
 *
 * @property array<string, mixed>|null $result
 * @property array<string, mixed>|null $context
 * @property string $status
 * @property string $workspace_id
 * @property string|null $agent_id
 * @property string|null $causality_id
 * @property int $causality_depth
 * @property string|null $channel_id
 * @property string|null $parent_task_id
 * @property Carbon|null $started_at
 * @property Carbon|null $completed_at
 * @property Carbon|null $due_at
 * @property Carbon|null $created_at
 * @property Carbon|null $updated_at
 */
class Task extends Model
{
    /** @use HasFactory<TaskFactory> */
    use BelongsToWorkspace, HasFactory;

    protected $table = 'tasks';

    protected $keyType = 'string';

    public $incrementing = false;

    public const TYPE_TICKET = 'ticket';

    public const TYPE_REQUEST = 'request';

    public const TYPE_ANALYSIS = 'analysis';

    public const TYPE_CONTENT = 'content';

    public const TYPE_RESEARCH = 'research';

    public const TYPE_CUSTOM = 'custom';

    public const STATUS_PENDING = 'pending';

    public const STATUS_ACTIVE = 'active';

    public const STATUS_PAUSED = 'paused';

    public const STATUS_COMPLETED = 'completed';

    public const STATUS_FAILED = 'failed';

    public const STATUS_CANCELLED = 'cancelled';

    public const PRIORITY_LOW = 'low';

    public const PRIORITY_NORMAL = 'normal';

    public const PRIORITY_HIGH = 'high';

    public const PRIORITY_URGENT = 'urgent';

    public const SOURCE_MANUAL = 'manual';

    public const SOURCE_CHAT = 'chat';

    public const SOURCE_ROUTINE = 'routine';

    public const SOURCE_AGENT_DELEGATION = 'agent_delegation';

    public const SOURCE_AGENT_ASK = 'agent_ask';

    public const SOURCE_AGENT_NOTIFY = 'agent_notify';

    protected $fillable = [
        'id',
        'workspace_id',
        'title',
        'description',
        'type',
        'status',
        'priority',
        'agent_id',
        'requester_id',
        'channel_id',
        'trigger_message_id',
        'list_item_id',
        'parent_task_id',
        'causality_id',
        'causality_depth',
        'source',
        'context',
        'result',
        'started_at',
        'completed_at',
        'due_at',
    ];

    protected function casts(): array
    {
        return [
            'context' => 'array',
            'result' => 'array',
            'started_at' => 'datetime',
            'completed_at' => 'datetime',
            'due_at' => 'datetime',
            'created_at' => 'datetime',
            'updated_at' => 'datetime',
        ];
    }

    /**
     * Override toArray to add camelCase versions for frontend compatibility
     */
    public function toArray(): array
    {
        $array = parent::toArray();

        if (array_key_exists('result', $array)) {
            $array['result'] = TaskTrace::redact($this->result);
        }

        $array['agentId'] = $this->agent_id;
        $array['requesterId'] = $this->requester_id;
        $array['channelId'] = $this->channel_id;
        $array['triggerMessageId'] = $this->trigger_message_id;
        $array['listItemId'] = $this->list_item_id;
        $array['parent_task_id'] = $array['parentTaskId'] = $this->projectedParentId();
        unset($array['parent_is_visible']);
        $array['source'] = $this->source;
        $array['startedAt'] = $this->started_at;
        $array['completedAt'] = $this->completed_at;
        $array['dueAt'] = $this->due_at;
        $array['createdAt'] = $this->created_at;
        $array['updatedAt'] = $this->updated_at;

        return $array;
    }

    /** Return the relationship key only when the caller's projection can see it. */
    public function projectedParentId(): ?string
    {
        return $this->getAttribute('parent_is_visible') === false ? null : $this->parent_task_id;
    }

    // Relationships

    /** @return BelongsTo<User, $this> */
    public function agent(): BelongsTo
    {
        return $this->belongsTo(User::class, 'agent_id');
    }

    /** @return BelongsTo<User, $this> */
    public function requester(): BelongsTo
    {
        return $this->belongsTo(User::class, 'requester_id');
    }

    /** @return BelongsTo<Channel, $this> */
    public function channel(): BelongsTo
    {
        return $this->belongsTo(Channel::class);
    }

    /** @return BelongsTo<Message, $this> */
    public function triggerMessage(): BelongsTo
    {
        return $this->belongsTo(Message::class, 'trigger_message_id');
    }

    /** @return BelongsTo<ListItem, $this> */
    public function listItem(): BelongsTo
    {
        return $this->belongsTo(ListItem::class);
    }

    /** @return BelongsTo<Task, $this> */
    public function parentTask(): BelongsTo
    {
        return $this->belongsTo(Task::class, 'parent_task_id');
    }

    /** @return HasMany<Task, $this> */
    public function subtasks(): HasMany
    {
        return $this->hasMany(Task::class, 'parent_task_id');
    }

    /** @return HasMany<TaskStep, $this> */
    public function steps(): HasMany
    {
        return $this->hasMany(TaskStep::class)->orderBy('created_at');
    }

    /** @return HasOne<AgentRunRecord, $this> */
    public function agentRun(): HasOne
    {
        return $this->hasOne(AgentRunRecord::class);
    }

    // Lifecycle Methods

    public function start(): self
    {
        $this->assertTransitionAllowed([self::STATUS_PENDING], self::STATUS_ACTIVE);

        $this->update([
            'status' => self::STATUS_ACTIVE,
            'started_at' => $this->started_at ?? now(),
            'completed_at' => null,
        ]);

        return $this;
    }

    public function pause(): self
    {
        if ($this->status === self::STATUS_PAUSED) {
            return $this;
        }

        $this->assertTransitionAllowed([self::STATUS_PENDING, self::STATUS_ACTIVE], self::STATUS_PAUSED);
        $this->update(['status' => self::STATUS_PAUSED]);
        $this->agentRun?->markWaiting();

        return $this;
    }

    public function resume(): self
    {
        if ($this->status === self::STATUS_PENDING) {
            return $this;
        }

        $this->assertTransitionAllowed([self::STATUS_PAUSED], self::STATUS_PENDING);

        // Resume returns assigned work to the queueable pending state. The
        // application service is responsible for dispatching exactly one job.
        $this->update(['status' => self::STATUS_PENDING, 'completed_at' => null]);
        $this->agentRun?->markQueued();

        return $this;
    }

    /** @param array<string, mixed>|null $result */
    public function complete(?array $result = null): self
    {
        if ($this->status === self::STATUS_COMPLETED) {
            return $this;
        }

        $this->assertTransitionAllowed([self::STATUS_PENDING, self::STATUS_ACTIVE, self::STATUS_PAUSED], self::STATUS_COMPLETED);
        $this->update([
            'status' => self::STATUS_COMPLETED,
            'completed_at' => now(),
            'result' => $result,
        ]);
        $this->agentRun?->markCompleted();

        return $this;
    }

    public function fail(?string $reason = null): self
    {
        if ($this->status === self::STATUS_FAILED) {
            return $this;
        }

        $this->assertTransitionAllowed([self::STATUS_PENDING, self::STATUS_ACTIVE, self::STATUS_PAUSED], self::STATUS_FAILED);
        $this->update([
            'status' => self::STATUS_FAILED,
            'completed_at' => now(),
            'result' => ['error' => $reason],
        ]);
        $this->agentRun?->markFailed($reason);

        return $this;
    }

    /** @param  (callable(Builder<Task>): Builder<Task>)|null  $visibleChildren */
    public function cancel(?callable $visibleChildren = null): self
    {
        if ($this->status === self::STATUS_CANCELLED) {
            return $this;
        }

        $this->assertTransitionAllowed([self::STATUS_PENDING, self::STATUS_ACTIVE, self::STATUS_PAUSED], self::STATUS_CANCELLED);

        $this->update([
            'status' => self::STATUS_CANCELLED,
            'completed_at' => now(),
        ]);

        // Cascade only work that has not reached a terminal state. Completed or
        // failed subtasks remain as historical evidence for the parent task.
        Task::where('workspace_id', $this->workspace_id)
            ->where('parent_task_id', $this->id)
            ->whereIn('status', [self::STATUS_ACTIVE, self::STATUS_PENDING, self::STATUS_PAUSED])
            ->when($visibleChildren, fn (Builder $query) => $visibleChildren($query))
            ->get()
            ->each(fn (Task $child) => $child->cancel($visibleChildren));

        // Queue workers and tools treat this timestamp as a cooperative stop
        // signal. A process already inside an external API call cannot be killed
        // safely, but it will not start another tool or deliver a response.
        $this->agentRun?->requestCancellation();

        return $this;
    }

    // Query Scopes

    /**
     * @param  Builder<static>  $query
     * @return Builder<static>
     */
    public function scopePending(Builder $query): Builder
    {
        return $query->where('status', self::STATUS_PENDING);
    }

    /**
     * @param  Builder<static>  $query
     * @return Builder<static>
     */
    public function scopeActive(Builder $query): Builder
    {
        return $query->where('status', self::STATUS_ACTIVE);
    }

    /**
     * @param  Builder<static>  $query
     * @return Builder<static>
     */
    public function scopeCompleted(Builder $query): Builder
    {
        return $query->where('status', self::STATUS_COMPLETED);
    }

    /**
     * @param  Builder<static>  $query
     * @return Builder<static>
     */
    public function scopeForAgent(Builder $query, string $agentId): Builder
    {
        return $query->where('agent_id', $agentId);
    }

    /**
     * @param  Builder<static>  $query
     * @return Builder<static>
     */
    public function scopeForRequester(Builder $query, string $requesterId): Builder
    {
        return $query->where('requester_id', $requesterId);
    }

    // Factory Methods

    /**
     * Create a pending task record for a queued agent job.
     */
    public static function createPending(Message $message, User $agent, string $channelId, string $source = self::SOURCE_CHAT): self
    {
        // AgentRespondJob starts pending tasks. Creating the row before dispatch
        // gives retries, delegation callbacks, and UI progress a stable ID.
        $task = self::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => $agent->workspace_id,
            'title' => Str::limit($message->content, 80),
            'description' => $message->content,
            'status' => self::STATUS_PENDING,
            'source' => $source,
            'agent_id' => $agent->id,
            'requester_id' => $message->author_id,
            'channel_id' => $channelId,
            'trigger_message_id' => $message->id,
        ]);

        AgentRunRecord::ensureForTask($task, AgentRunRecord::KIND_CHAT, 3);

        return $task;
    }

    // Helper Methods

    public function isActive(): bool
    {
        return $this->status === self::STATUS_ACTIVE;
    }

    public function isPending(): bool
    {
        return $this->status === self::STATUS_PENDING;
    }

    public function isCompleted(): bool
    {
        return $this->status === self::STATUS_COMPLETED;
    }

    public function isClosed(): bool
    {
        return in_array($this->status, [
            self::STATUS_COMPLETED,
            self::STATUS_FAILED,
            self::STATUS_CANCELLED,
        ]);
    }

    public function isTerminal(): bool
    {
        return $this->isClosed();
    }

    /**
     * Reject lifecycle rewrites that would resurrect or overwrite history.
     * Idempotent transitions are accepted because Telegram callbacks and UI
     * retries can legitimately repeat the same command.
     *
     * @param  list<string>  $from
     */
    private function assertTransitionAllowed(array $from, string $to): void
    {
        if ($this->status === $to) {
            return;
        }

        if (! in_array($this->status, $from, true)) {
            throw new \DomainException("Task [{$this->id}] cannot transition from [{$this->status}] to [{$to}].");
        }
    }

    /** @param array<string, mixed> $metadata */
    public function addStep(string $description, string $type = 'action', array $metadata = []): TaskStep
    {
        // Steps are append-only progress records for humans and agents. Keep
        // metadata structured so runtime events can be inspected later.
        /** @var TaskStep */
        return $this->steps()->create([
            'id' => (string) Str::uuid(),
            'description' => $description,
            'step_type' => $type,
            'status' => TaskStep::STATUS_PENDING,
            'metadata' => $metadata,
        ]);
    }
}
