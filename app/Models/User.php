<?php

namespace App\Models;

use App\Events\AgentStatusUpdated;
use Carbon\Carbon;
use Database\Factories\UserFactory;
use Illuminate\Contracts\Auth\MustVerifyEmail;
use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Relations\BelongsTo;
use Illuminate\Database\Eloquent\Relations\BelongsToMany;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Illuminate\Foundation\Auth\User as Authenticatable;
use Illuminate\Notifications\Notifiable;

/**
 * Human or agent identity inside OpenCompany.
 *
 * Humans join workspaces through workspace_members. Agents belong directly to a
 * workspace and carry runtime fields such as brain, behavior mode, status,
 * manager hierarchy, identity-document folder, and waiting state for approvals
 * or delegated subtasks.
 *
 * @property string|null $status
 * @property string|null $type
 * @property string|null $workspace_id
 * @property array<string>|null $awaiting_delegation_ids
 * @property Carbon|null $sleeping_until
 * @property Carbon|null $bootstrapped_at
 * @property Carbon|null $last_seen_at
 * @property Carbon|null $email_verified_at
 */
class User extends Authenticatable implements MustVerifyEmail
{
    /** @use HasFactory<UserFactory> */
    use HasFactory, Notifiable;

    protected $keyType = 'string';

    public $incrementing = false;

    protected $fillable = [
        'id',
        'name',
        'avatar',
        'type',
        'agent_type',
        'brain',
        'docs_folder_id',
        'status',
        'presence',
        'last_seen_at',
        'current_task',
        'email',
        'password',
        'is_ephemeral',
        'awaiting_approval_id',
        'awaiting_delegation_ids',
        'must_wait_for_approval',
        'sleeping_until',
        'sleeping_reason',
        'bootstrapped_at',
        'manager_id',
        'workspace_id',
    ];

    protected $hidden = [
        'password',
        'remember_token',
    ];

    /**
     * Runtime fields are cast here because queue workers and agent tools mutate
     * them frequently. Keep awaiting_delegation_ids as an array so add/remove
     * helpers remain idempotent across retries.
     */
    protected function casts(): array
    {
        return [
            'email_verified_at' => 'datetime',
            'last_seen_at' => 'datetime',
            'password' => 'hashed',
            'is_ephemeral' => 'boolean',
            'must_wait_for_approval' => 'boolean',
            'sleeping_until' => 'datetime',
            'bootstrapped_at' => 'datetime',
            'awaiting_delegation_ids' => 'array',
        ];
    }

    /**
     * Override toArray to add camelCase versions for frontend compatibility
     *
     * @return array<string, mixed>
     */
    public function toArray(): array
    {
        $array = parent::toArray();

        // Frontend pages still consume camelCase fields. Preserve these aliases
        // while backend code continues to use Laravel's snake_case attributes.
        $array['agentType'] = $this->agent_type;
        $array['brain'] = $this->brain;
        $array['docsFolderId'] = $this->docs_folder_id;
        $array['lastSeenAt'] = $this->last_seen_at;
        $array['currentTask'] = $this->current_task;
        $array['isEphemeral'] = $this->is_ephemeral;
        $array['awaitingApprovalId'] = $this->awaiting_approval_id;
        $array['awaitingDelegationIds'] = $this->awaiting_delegation_ids;
        $array['mustWaitForApproval'] = $this->must_wait_for_approval;
        $array['managerId'] = $this->manager_id;
        $array['workspaceId'] = $this->workspace_id;

        return $array;
    }

    // Relationships

    /** @return BelongsTo<ApprovalRequest, $this> */
    public function awaitingApproval(): BelongsTo
    {
        return $this->belongsTo(ApprovalRequest::class, 'awaiting_approval_id');
    }

    /** @return BelongsTo<User, $this> */
    public function manager(): BelongsTo
    {
        return $this->belongsTo(User::class, 'manager_id');
    }

    /**
     * Workspace this agent belongs to (null for human users).
     *
     * @return BelongsTo<Workspace, $this>
     */
    public function workspace(): BelongsTo
    {
        return $this->belongsTo(Workspace::class);
    }

    /**
     * Workspaces this human user is a member of.
     *
     * @return BelongsToMany<Workspace, $this>
     */
    public function workspaces(): BelongsToMany
    {
        return $this->belongsToMany(Workspace::class, 'workspace_members')
            ->withPivot('role')
            ->withTimestamps();
    }

    /** @return HasMany<User, $this> */
    public function directReports(): HasMany
    {
        return $this->hasMany(User::class, 'manager_id');
    }

    /** @return HasMany<ActivityStep, $this> */
    public function activitySteps(): HasMany
    {
        return $this->hasMany(ActivityStep::class);
    }

    /** @return HasMany<ChannelMember, $this> */
    public function channelMemberships(): HasMany
    {
        return $this->hasMany(ChannelMember::class);
    }

    /** @return BelongsToMany<Channel, $this, ChannelMember> */
    public function channels(): BelongsToMany
    {
        return $this->belongsToMany(Channel::class, 'channel_members')
            ->using(ChannelMember::class)
            ->withPivot('id', 'unread_count', 'joined_at');
    }

    /** @return HasMany<Message, $this> */
    public function messages(): HasMany
    {
        return $this->hasMany(Message::class, 'author_id');
    }

    /** @return HasMany<Task, $this> */
    public function tasks(): HasMany
    {
        return $this->hasMany(Task::class, 'assignee_id');
    }

    /** @return HasMany<Document, $this> */
    public function documents(): HasMany
    {
        return $this->hasMany(Document::class, 'author_id');
    }

    /** @return BelongsTo<Document, $this> */
    public function docsFolder(): BelongsTo
    {
        return $this->belongsTo(Document::class, 'docs_folder_id');
    }

    /** @return HasMany<Activity, $this> */
    public function activities(): HasMany
    {
        return $this->hasMany(Activity::class, 'actor_id');
    }

    /** @return HasMany<Notification, $this> */
    public function notifications(): HasMany
    {
        return $this->hasMany(Notification::class);
    }

    /** @return HasMany<CalendarEvent, $this> */
    public function calendarEvents(): HasMany
    {
        return $this->hasMany(CalendarEvent::class, 'created_by');
    }

    /** @return BelongsToMany<CalendarEvent, $this> */
    public function calendarAttendances(): BelongsToMany
    {
        return $this->belongsToMany(CalendarEvent::class, 'calendar_event_attendees', 'user_id', 'event_id')
            ->withPivot('status')
            ->withTimestamps();
    }

    /** @return HasMany<DataTable, $this> */
    public function dataTables(): HasMany
    {
        return $this->hasMany(DataTable::class, 'created_by');
    }

    /** @return HasMany<UserExternalIdentity, $this> */
    public function externalIdentities(): HasMany
    {
        return $this->hasMany(UserExternalIdentity::class);
    }

    /** @return HasMany<AgentPermission, $this> */
    public function agentPermissions(): HasMany
    {
        return $this->hasMany(AgentPermission::class, 'agent_id');
    }

    /** @return HasMany<AgentPermission, $this> */
    public function toolPermissions(): HasMany
    {
        return $this->agentPermissions()->where('scope_type', 'tool');
    }

    /** @return HasMany<AgentPermission, $this> */
    public function channelPermissions(): HasMany
    {
        return $this->agentPermissions()->where('scope_type', 'channel');
    }

    /** @return HasMany<AgentPermission, $this> */
    public function folderPermissions(): HasMany
    {
        return $this->agentPermissions()->where('scope_type', 'folder');
    }

    /** @return HasMany<AgentPermission, $this> */
    public function fileFolderPermissions(): HasMany
    {
        return $this->agentPermissions()->where('scope_type', 'file_folder');
    }

    // Helper methods
    public function isAwaitingApproval(): bool
    {
        return $this->awaiting_approval_id !== null;
    }

    public function isSleeping(): bool
    {
        return $this->status === 'sleeping';
    }

    public function clearAwaitingApproval(): void
    {
        // Clearing approval puts the agent back to idle unless another finalizer
        // later resolves sleeping/delegation state via resolveIdleStatus().
        $this->update(['awaiting_approval_id' => null, 'status' => 'idle']);
    }

    public function addAwaitingDelegation(string $taskId): void
    {
        $ids = $this->awaiting_delegation_ids ?? [];
        $ids[] = $taskId;

        // Store unique task IDs so repeated tool calls or queue retries do not
        // leave duplicate waits that would keep the agent stuck.
        $this->update(['awaiting_delegation_ids' => array_unique($ids)]);
    }

    public function removeAwaitingDelegation(string $taskId): void
    {
        $ids = $this->awaiting_delegation_ids ?? [];
        $ids = array_values(array_filter($ids, fn ($id) => $id !== $taskId));
        $this->update(['awaiting_delegation_ids' => empty($ids) ? null : $ids]);
    }

    public function isAwaitingDelegation(): bool
    {
        return ! empty($this->awaiting_delegation_ids);
    }

    /**
     * Refresh from DB and set the correct idle/sleeping/awaiting status.
     *
     * Used in job `finally` blocks to ensure the agent's status reflects
     * its current state after execution completes.
     */
    public function resolveIdleStatus(): void
    {
        $this->refresh();

        // Paused/offline are operator-owned gates, not transient runtime states.
        // A job finalizer must never wake an agent that an admin explicitly
        // stopped while the job was running.
        if (in_array($this->status, ['paused', 'offline'], true)) {
            safeBroadcast(new AgentStatusUpdated($this), 'agent status');

            return;
        }

        $status = match (true) {
            (bool) $this->sleeping_until => 'sleeping',
            (bool) $this->awaiting_approval_id => 'awaiting_approval',
            ! empty($this->awaiting_delegation_ids) => 'awaiting_delegation',
            default => 'idle',
        };

        $this->update(['status' => $status]);
        safeBroadcast(new AgentStatusUpdated($this), 'agent status');
    }

    public function isAgent(): bool
    {
        return $this->type === 'agent';
    }

    public function isHuman(): bool
    {
        return $this->type === 'human';
    }

    /** Check if user is an admin of the given (or current) workspace. */
    public function isWorkspaceAdmin(?Workspace $workspace = null): bool
    {
        $ws = $workspace ?? app('currentWorkspace');

        return $this->workspaces()
            ->where('workspaces.id', $ws->id)
            ->wherePivot('role', 'admin')
            ->exists();
    }

    /** Get user's role in the given workspace, or null if not a member. */
    public function currentWorkspaceRole(Workspace $workspace): ?string
    {
        $membership = $this->workspaces()
            ->where('workspaces.id', $workspace->id)
            ->first();

        return $membership?->pivot?->role;
    }
}
