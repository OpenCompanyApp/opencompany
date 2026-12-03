<?php

namespace App\Models;

use App\Domain\Authorization\Application\OnBehalfOf;
use App\Domain\Vfs\OpenCompany\Approvals\VfsSecretRedactor;
use App\Events\WorkApprovalChanged;
use App\Models\Concerns\BelongsToWorkspace;
use Database\Factories\ApprovalRequestFactory;
use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;
use Illuminate\Support\Carbon;
use Illuminate\Support\Str;

/**
 * Human approval record for tool execution or access expansion.
 *
 * tool_execution_context stores the exact tool/scope parameters that may be
 * executed after approval. Treat it as sensitive runtime data: it explains what
 * the human approved and lets ApprovalExecutionService resume the waiting agent.
 *
 * Tenancy: `workspace_id` is the authoritative tenant link. Approvals may have
 * no channel (e.g. ContactAgent access requests), so scoping through
 * `channel.workspace_id` silently hid them; always use `forWorkspace()`.
 * ApprovalExecutionService refuses to execute an approval whose workspace_id
 * differs from the requesting agent's workspace. Who may resolve an approval is
 * decided by ApprovalResolutionPolicy, not by this model.
 *
 * @property array<string, mixed>|null $tool_execution_context
 * @property-read User|null $requester
 * @property-read User|null $respondedBy
 * @property Carbon|null $expires_at
 * @property Carbon|null $purge_completed_at
 * @property Carbon|null $responded_at
 */
class ApprovalRequest extends Model
{
    /** @use HasFactory<ApprovalRequestFactory> */
    use BelongsToWorkspace;

    use HasFactory;

    protected $keyType = 'string';

    public $incrementing = false;

    protected $fillable = [
        'id',
        'workspace_id',
        'type',
        'title',
        'description',
        'requester_id',
        'amount',
        'status',
        'responded_by_id',
        'responded_at',
        'expires_at',
        'tool_execution_context',
        'channel_id',
    ];

    /**
     * Safety net: derive a missing workspace_id at creation time.
     *
     * Creation sites set workspace_id explicitly; this hook protects future or
     * forgotten creators. Order: channel workspace -> requesting agent's
     * workspace -> active workspace. Rows that still end up NULL are invisible
     * to every scoped API (fail closed).
     */
    protected static function booted(): void
    {
        // On-behalf-of principal (pillar 5): stamp the ambient run's human
        // principal on every tool approval so ApprovalExecutionService can
        // re-check the access intersection when the approved call replays
        // outside its run. Creators may set it explicitly.
        static::creating(function (self $approval): void {
            $context = $approval->tool_execution_context;
            $principal = app(OnBehalfOf::class)->currentPrincipalId();
            if (is_array($context) && $principal !== null && ! array_key_exists('on_behalf_of_user_id', $context)) {
                $context['on_behalf_of_user_id'] = $principal;
                $approval->tool_execution_context = $context;
            }
        });

        static::creating(function (self $approval): void {
            if ($approval->workspace_id) {
                return;
            }

            if ($approval->channel_id) {
                $approval->workspace_id = Channel::query()->whereKey($approval->channel_id)->value('workspace_id');
            }

            if (! $approval->workspace_id && $approval->requester_id) {
                $approval->workspace_id = User::query()
                    ->whereKey($approval->requester_id)
                    ->where('type', 'agent')
                    ->value('workspace_id');
            }

            if (! $approval->workspace_id && app()->bound('currentWorkspace')) {
                $approval->workspace_id = app('currentWorkspace')->id;
            }
        });

        static::created(function (self $approval): void {
            if ($approval->workspace_id !== null) {
                safeBroadcast(new WorkApprovalChanged($approval), 'public approval creation');
            }
        });
    }

    protected function casts(): array
    {
        return [
            'amount' => 'decimal:2',
            'responded_at' => 'datetime',
            'expires_at' => 'datetime',
            'purge_completed_at' => 'datetime',
            'tool_execution_context' => 'array',
        ];
    }

    /** Read the native runtime link without passing malformed IDs to PostgreSQL. */
    public function runtimeRunId(): ?string
    {
        $id = $this->tool_execution_context['runtime']['run_id'] ?? null;

        return is_string($id) && Str::isUuid($id) ? $id : null;
    }

    /** Pending approvals become unanswerable at their deadline, even between sweeps. */
    public function effectiveStatus(): string
    {
        return $this->status === 'pending' && $this->expires_at?->lte(now()) ? 'expired' : $this->status;
    }

    /**
     * Serialize approval records for APIs without exposing tool secrets.
     *
     * The raw `tool_execution_context` attribute remains available on the model
     * instance for ApprovalExecutionService. Only array/JSON presentation is
     * redacted so humans can inspect approval history safely.
     *
     * Redaction is the precise VfsSecretRedactor (secret-named keys and known
     * credential formats), the same as the VFS `/approvals` view: ids, UUIDs,
     * hashes and paths stay readable so approvals can be told apart. The
     * legacy redactSecretValue() heuristic (any 32+ character token) is kept
     * only for outbound chat rendering (Telegram), where over-redaction is
     * the safer failure.
     *
     * @return array<string, mixed>
     */
    public function toArray(): array
    {
        $array = parent::toArray();

        if (array_key_exists('title', $array)) {
            $array['title'] = VfsSecretRedactor::redact($array['title']);
        }
        if (array_key_exists('description', $array)) {
            $array['description'] = VfsSecretRedactor::redact($array['description']);
        }
        if (array_key_exists('tool_execution_context', $array)) {
            $array['tool_execution_context'] = VfsSecretRedactor::redact($array['tool_execution_context']);
        }
        $vfs = $this->tool_execution_context['vfs_approval'] ?? null;
        if (is_array($vfs)) {
            $array['source'] = 'VFS';
            $array['resource'] = $vfs['subject'] ?? null;
            $array['scope'] = $vfs['approval_tool'] ?? null;
            $array['details'] = $this->vfsApprovalDetails($vfs);
        }

        return $array;
    }

    public static function redactSecretValue(mixed $value): mixed
    {
        if (is_array($value)) {
            $redacted = [];
            foreach ($value as $key => $item) {
                $keyString = (string) $key;
                $redacted[$key] = preg_match('/(secret|token|auth|api[_-]?key|authorization|password|credential|bearer|cookie|session)/i', $keyString) === 1
                    ? '[redacted]'
                    : self::redactSecretValue($item);
            }

            return $redacted;
        }

        if (is_string($value)) {
            $redacted = preg_replace('/\b(authorization\s*:\s*(?:bearer|basic)\s+)[^\r\n,;]+/i', '$1[redacted]', $value) ?? $value;
            $redacted = preg_replace('/\b(secret|token|auth|api[_-]?key|authorization|password|credential|bearer|cookie|session)(\s*[:=]\s*)([^\s,&;]+)/i', '$1$2[redacted]', $redacted) ?? $redacted;
            $redacted = preg_replace('/\b(bearer|basic)\s+([A-Za-z0-9._~+\/=-]+(?:\s+[A-Za-z0-9._~+\/=-]+)?)/i', '$1 [redacted]', $redacted) ?? $redacted;
            $redacted = preg_replace('/([?&](?:access_token|client_secret|secret|token|auth|api[_-]?key|authorization|password|credential|bearer|session)=)([^&\s]+)/i', '$1[redacted]', $redacted) ?? $redacted;

            if (preg_match('/(sk-[A-Za-z0-9_-]{12,}|[A-Za-z0-9_\/+=-]{32,})/', $redacted) === 1) {
                return '[redacted]';
            }

            return $redacted;
        }

        return $value;
    }

    /**
     * @param  array<string, mixed>  $vfs
     */
    private function vfsApprovalDetails(array $vfs): string
    {
        $lines = [
            'Operation: '.($vfs['operation'] ?? 'unknown'),
            'Subject: '.($vfs['subject'] ?? 'unknown'),
            'Required tools: '.implode(', ', array_filter((array) ($vfs['required_tools'] ?? []), 'is_string')),
            'Approval tool: '.($vfs['approval_tool'] ?? 'unknown'),
        ];

        if (is_array($vfs['preview'] ?? null)) {
            $lines[] = 'Preview: '.json_encode(VfsSecretRedactor::redact($vfs['preview']), JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES);
        }

        return implode("\n", $lines);
    }

    /** @return BelongsTo<Channel, $this> */
    public function channel(): BelongsTo
    {
        return $this->belongsTo(Channel::class);
    }

    /** @return BelongsTo<User, $this> */
    public function requester(): BelongsTo
    {
        return $this->belongsTo(User::class, 'requester_id');
    }

    /** A recorded decision keeps its public human attribution after membership changes.
     *
     * @return BelongsTo<User, $this>
     */
    public function decisionActor(): BelongsTo
    {
        return $this->respondedBy()->where('users.type', 'human');
    }

    /** @return BelongsTo<User, $this> */
    public function respondedBy(): BelongsTo
    {
        return $this->belongsTo(User::class, 'responded_by_id');
    }
}
