<?php

namespace App\Domain\Chat\Telegram\Application;

use App\Domain\Accounts\Application\SpaLinks;
use App\Domain\Authorization\Application\ApprovalResolutionDenied;
use App\Domain\Authorization\Application\AuthorizationFacts;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Work\Application\ManageTasks;
use App\Jobs\RecoverTelegramOperation;
use App\Domain\Routines\Application\ManageRoutines;
use App\Models\ApprovalRequest;
use App\Models\Document;
use App\Models\IntegrationSetting;
use App\Models\Routine;
use App\Models\Task;
use App\Models\TaskStep;
use App\Models\TelegramConversation;
use App\Models\TelegramDelivery;
use App\Models\TelegramIntegrationProfile;
use App\Models\TelegramSubscription;
use App\Models\TelegramUpdateReceipt;
use App\Models\User;
use App\Models\UserExternalIdentity;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use App\Models\WorkspaceMember;
use App\Services\ApprovalExecutionService;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Pagination\CursorPaginator;
use Illuminate\Support\Collection;
use Illuminate\Support\Str;

/**
 * Resolves signed Telegram launches and carries out Mini App reads and commands.
 * The signature binds the Telegram user and bot, then workspace membership and
 * the relevant resource policy govern access to OpenCompany records. Bot tokens
 * are used only for verification and never returned to the caller.
 *
 * @phpstan-type LaunchMatch array{setting: IntegrationSetting, telegram_user_id: string, verified: array<string, mixed>}
 * @phpstan-type LaunchContext array{setting: IntegrationSetting, telegram_user_id: string, verified: array<string, mixed>, workspace: Workspace, identity: UserExternalIdentity, telegram_user: array<string, mixed>}
 */
class TelegramMiniApp
{
    public const PANELS = ['identity', 'settings', 'approvals', 'tasks', 'files', 'docs', 'routine', 'notifications'];

    public function __construct(
        private readonly TelegramMiniAppVerifier $verifier,
        private readonly AuthorizationService $authorization,
        private readonly AuthorizationFacts $facts,
    ) {}

    /**
     * Legacy discovery returns all eligible workspaces ordered by name.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    public function workspaces(array $data): array
    {
        [$userId, $memberships, $settings] = $this->launchMemberships($data['init_data'], defaultOnly: false);

        return [
            'telegram' => ['user_id' => $userId],
            'workspaces' => Workspace::whereIn('id', $memberships->keys())->orderBy('name')->get()
                ->map(fn (Workspace $workspace) => $this->workspaceSummary($workspace, $memberships, $settings)),
        ];
    }

    /**
     * Page through workspaces whose active Mini App bot and membership both match the launch.
     *
     * @return CursorPaginator<int, array<string, mixed>>
     */
    public function discover(string $initData, int $limit, ?string $cursor): CursorPaginator
    {
        [, $memberships, $settings] = $this->launchMemberships($initData, defaultOnly: true);

        return Workspace::whereIn('id', $memberships->keys())->orderBy('id')->cursorPaginate($limit, cursor: $cursor ?? '')
            ->through(fn (Workspace $workspace) => $this->workspaceSummary($workspace, $memberships, $settings));
    }

    /**
     * Verify before disclosing memberships; the signed bot may serve several workspaces.
     *
     * @return array{string, Collection<string, WorkspaceMember>, Collection<string, LaunchMatch>}
     */
    private function launchMemberships(string $initData, bool $defaultOnly): array
    {
        $this->ensureEnabled();
        $settings = collect($this->verifiedMiniAppSettings($initData, $defaultOnly))->keyBy(fn (array $match) => $match['setting']->workspace_id);
        if ($settings->isEmpty()) {
            throw new TelegramMiniAppFailure(401, ['error' => 'invalid_init_data']);
        }

        $userId = $settings->first()['telegram_user_id'];
        $identity = $this->linkedIdentity($userId);
        $memberships = WorkspaceMember::where('user_id', $identity->user_id)
            ->whereIn('workspace_id', $settings->keys())->get()->keyBy('workspace_id');
        if ($memberships->isEmpty()) {
            throw $this->unlinked($userId);
        }

        return [$userId, $memberships, $settings];
    }

    /**
     * @param  Collection<string, WorkspaceMember>  $memberships
     * @param  Collection<string, LaunchMatch>  $settings
     * @return array<string, mixed>
     */
    private function workspaceSummary(Workspace $workspace, Collection $memberships, Collection $settings): array
    {
        return [
            'id' => (string) $workspace->id,
            'name' => $workspace->name,
            'slug' => $workspace->slug,
            'role' => $memberships[$workspace->id]->role,
            'bot_username' => $settings[$workspace->id]['setting']->getConfigValue('bot_username'),
        ];
    }

    /** The feature switch is enforced consistently for discovery, reads and commands. */
    private function ensureEnabled(): void
    {
        if (! config('telegram.mini_app_enabled', true)) {
            throw new TelegramMiniAppFailure(404, ['error' => 'telegram_mini_app_disabled']);
        }
    }

    private function linkedIdentity(string $telegramUserId): UserExternalIdentity
    {
        $identity = UserExternalIdentity::with('user')
            ->where('provider', 'telegram')->where('external_id', $telegramUserId)->first();

        if (! $identity || ! $identity->user) {
            throw $this->unlinked($telegramUserId);
        }

        return $identity;
    }

    private function unlinked(string $id): TelegramMiniAppFailure
    {
        return new TelegramMiniAppFailure(403, [
            'error' => 'telegram_user_not_linked',
            'needs_link' => true,
            'telegram_user_id' => $id,
        ]);
    }

    /**
     * Resolve fresh signed context on every request. No session or ambient workspace is trusted.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    public function session(array $data, bool $v1 = false): array
    {
        $this->ensureEnabled();
        $context = $v1
            ? $this->resolveV1Context($data['workspace_id'], $data['init_data'])
            : $this->resolveMiniAppContext($data['workspace_id'], $data['init_data']);
        $workspace = $context['workspace'];
        $identity = $context['identity'];
        $telegramUser = $context['telegram_user'];
        $telegramUserId = $context['telegram_user_id'];
        $verified = $context['verified'];

        return [
            'workspace' => [
                'id' => $workspace->id,
                'name' => $workspace->name,
                'slug' => $workspace->slug,
            ],
            'user' => [
                'id' => $identity->user->id,
                'name' => $identity->user->name,
                'role' => $identity->user->currentWorkspaceRole($workspace),
            ],
            'telegram' => [
                'user_id' => $telegramUserId,
                'username' => $telegramUser['username'] ?? null,
                'start_param' => $verified['start_param'] ?? null,
                'chat_type' => $verified['chat_type'] ?? null,
            ],
            'panels' => array_values(array_filter(self::PANELS, fn (string $panel): bool => ! $v1 || ! in_array($panel, ['settings', 'notifications'], true)
                    || $this->authorization->allows($identity->user, 'settings.read', $workspace, workspace: $workspace)
            )),
        ];
    }

    /**
     * Read a compact workspace panel or an optional resource detail.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    public function panel(array $data, bool $v1 = false): array
    {
        $this->ensureEnabled();
        $context = $v1
            ? $this->resolveV1Context($data['workspace_id'], $data['init_data'])
            : $this->resolveMiniAppContext($data['workspace_id'], $data['init_data']);
        $workspace = $context['workspace'];
        $setting = $context['setting'];
        $targetId = $data['target_id'] ?? null;
        if ($v1 && in_array($data['panel'], ['settings', 'notifications'], true)) {
            $this->authorization->authorize($context['identity']->user, 'settings.read', $workspace, workspace: $workspace);
        }

        $payload = match ($data['panel']) {
            'identity' => $this->identityPanel($workspace, $context),
            'settings' => $this->settingsPanel($workspace, $setting, $context['identity'], $v1),
            'approvals' => $this->approvalsPanel($workspace, $targetId),
            'tasks' => $this->tasksPanel($workspace, $targetId),
            'files' => $this->filesPanel($workspace, $targetId),
            'docs' => $this->docsPanel($workspace, $targetId, $v1 ? $context['identity']->user : null),
            'routine' => $this->routinePanel($workspace, $targetId),
            'notifications' => $this->notificationsPanel($workspace, $setting),
            default => throw new \LogicException('Unvalidated Mini App operation.'),
        };

        if ($payload === null) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'panel_target_not_found',
            ]);
        }

        return [
            'panel' => $data['panel'],
            'data' => $payload,
        ];
    }

    /**
     * Execute a command after rechecking the signed actor's workspace and mutation policy.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    public function action(array $data, bool $v1 = false): array
    {
        $context = $this->commandContext($data, $v1);
        $workspace = $context['workspace'];
        $setting = $context['setting'];

        $payload = match ($data['action']) {
            'set_default_agent' => $this->setMiniAppDefaultAgent($workspace, $setting, $data),
            'set_conversation_mode' => $this->setMiniAppConversationMode($workspace, $setting, $data),
            'set_notification' => $this->setMiniAppNotification($workspace, $setting, $data),
            'set_digest' => $this->setMiniAppDigest($workspace, $setting, $data),
            'revoke_telegram_identity' => $this->revokeMiniAppTelegramIdentity($workspace, $context, $data),
            'repair_telegram_state' => $this->repairMiniAppTelegramState($setting, $data),
            'retry_telegram_delivery' => $this->retryMiniAppTelegramDelivery($setting, $data),
            'replay_telegram_receipt' => $this->replayMiniAppTelegramReceipt($setting, $data),
            'pause_task', 'resume_task', 'cancel_task' => $this->setMiniAppTaskLifecycle($workspace, $data),
            'approve_approval', 'reject_approval' => $this->setMiniAppApprovalDecision($workspace, $context, $data),
            'run_routine', 'pause_routine', 'resume_routine' => $this->setMiniAppRoutineState($workspace, $data),
            default => throw new \LogicException('Unvalidated Mini App operation.'),
        };

        return [
            'action' => $data['action'],
            'data' => $payload,
        ];
    }

    /**
     * Resolve policy and the exact target before a v1 command may replay.
     * The returned operation enqueues work using only the verified target.
     *
     * @param  array<string, mixed>  $data
     * @return array{actor_id: string, operation: \Closure(): void}
     */
    public function prepareReplayableCommand(array $data): array
    {
        $context = $this->commandContext($data, v1: true);
        $workspace = $context['workspace'];
        $setting = $context['setting'];
        $operation = match ($data['action']) {
            'run_routine' => $this->prepareRoutineRun($this->resolveMiniAppRoutine($workspace, $data, exact: true)),
            'retry_telegram_delivery' => $this->prepareRecovery($this->resolveMiniAppDelivery($setting, $data)),
            'replay_telegram_receipt' => $this->prepareRecovery($this->resolveMiniAppReceipt($setting, $data)),
            default => throw new \LogicException('Unvalidated replayable Mini App command.'),
        };

        return ['actor_id' => (string) $context['identity']->user_id, 'operation' => $operation];
    }

    private function prepareRoutineRun(Routine $routine): \Closure
    {
        return function () use ($routine): void {
            app(ManageRoutines::class)->dispatch($routine);
        };
    }

    private function prepareRecovery(TelegramDelivery|TelegramUpdateReceipt $target): \Closure
    {
        return static function () use ($target): void {
            RecoverTelegramOperation::dispatch($target)->afterCommit();
        };
    }

    /**
     * Bind the signed actor to the workspace before making a policy decision.
     *
     * @param  array<string, mixed>  $data
     * @return LaunchContext
     */
    private function commandContext(array $data, bool $v1): array
    {
        $this->ensureEnabled();
        $context = $v1
            ? $this->resolveV1Context($data['workspace_id'], $data['init_data'])
            : $this->resolveMiniAppContext($data['workspace_id'], $data['init_data']);
        $workspace = $context['workspace'];
        $resourceCommand = str_ends_with($data['action'], '_task')
            || str_ends_with($data['action'], '_approval')
            || str_ends_with($data['action'], '_routine');

        if ($v1) {
            $actor = $context['identity']->user;
            $this->authorization->authorize($actor, 'workspace.write', $workspace, workspace: $workspace);
            if (! $resourceCommand) {
                $this->authorization->authorize($actor, 'settings.update', $workspace, workspace: $workspace);
            }
        } elseif (! $resourceCommand && ! $this->canManageTelegramSettings($context)) {
            throw new TelegramMiniAppFailure(403, ['error' => 'telegram_admin_required']);
        }

        return $context;
    }

    /**
     * Identify Telegram integration settings whose bot token signed this Mini
     * App launch. Workspace selection cannot trust a caller-supplied workspace
     * id, so it verifies the Telegram init data against enabled Telegram bot
     * tokens first and only then intersects the signed Telegram user with their
     * OpenCompany workspace memberships.
     *
     * @return list<LaunchMatch>
     */
    private function verifiedMiniAppSettings(string $initData, bool $defaultOnly = false): array
    {
        $matches = [];

        $query = IntegrationSetting::where('integration_id', 'telegram')->where('enabled', true);
        $settings = $defaultOnly
            ? $query->forAccount(null)->orderBy('id')->get()->unique('workspace_id')
            : $query->get();

        foreach ($settings as $setting) {
            $token = $setting->getConfigValue('api_key');
            if (! is_string($token) || $token === '') {
                continue;
            }

            try {
                $verified = $this->verifier->verify($initData, $token);
            } catch (\InvalidArgumentException) {
                continue;
            }

            $telegramUser = is_array($verified['user'] ?? null) ? $verified['user'] : [];
            $telegramUserId = isset($telegramUser['id']) ? (string) $telegramUser['id'] : '';
            if ($telegramUserId === '') {
                continue;
            }

            $matches[] = [
                'setting' => $setting,
                'telegram_user_id' => $telegramUserId,
                'verified' => $verified,
            ];
        }

        return $matches;
    }

    /**
     * Authenticate before resolving the workspace ID. A valid launch cannot
     * distinguish a missing workspace, another bot's workspace, or a foreign membership.
     *
     * @return LaunchContext
     */
    private function resolveV1Context(string $workspaceId, string $initData): array
    {
        $settings = collect($this->verifiedMiniAppSettings($initData, defaultOnly: true));
        if ($settings->isEmpty()) {
            throw new TelegramMiniAppFailure(401, ['error' => 'invalid_init_data']);
        }

        $identity = $this->linkedIdentity($settings->first()['telegram_user_id']);
        $match = $settings->first(fn (array $context) => (string) $context['setting']->workspace_id === $workspaceId);
        $workspace = $match['setting']->workspace ?? null;
        if ($workspace === null || ! $this->belongsToWorkspace($identity->user_id, $workspace)) {
            throw new TelegramMiniAppFailure(404, ['error' => 'workspace_not_found']);
        }

        return [
            ...$match,
            'workspace' => $workspace,
            'identity' => $identity,
            'telegram_user' => $match['verified']['user'],
        ];
    }

    /**
     * @return LaunchContext
     */
    private function resolveMiniAppContext(string $workspaceId, string $initData): array
    {
        $workspace = Workspace::findOrFail($workspaceId);
        $setting = IntegrationSetting::where('workspace_id', $workspace->id)
            ->where('integration_id', 'telegram')
            ->where('enabled', true)
            ->default()
            ->first();

        if (! $setting || ! is_string($setting->getConfigValue('api_key')) || $setting->getConfigValue('api_key') === '') {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_not_configured',
            ]);
        }

        try {
            $verified = $this->verifier->verify($initData, (string) $setting->getConfigValue('api_key'));
        } catch (\InvalidArgumentException $e) {
            throw new TelegramMiniAppFailure(401, [
                'error' => 'invalid_init_data',
                'message' => $e->getMessage(),
            ]);
        }

        $telegramUser = is_array($verified['user'] ?? null) ? $verified['user'] : [];
        $telegramUserId = isset($telegramUser['id']) ? (string) $telegramUser['id'] : '';
        if ($telegramUserId === '') {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'missing_telegram_user',
            ]);
        }

        $identity = UserExternalIdentity::with('user')
            ->where('provider', 'telegram')
            ->where('external_id', $telegramUserId)
            ->first();

        if (! $identity || ! $identity->user || ! $this->belongsToWorkspace($identity->user_id, $workspace)) {
            throw new TelegramMiniAppFailure(403, [
                'error' => 'telegram_user_not_linked',
                'needs_link' => true,
                'telegram_user_id' => $telegramUserId,
            ]);
        }

        return [
            'workspace' => $workspace,
            'setting' => $setting,
            'identity' => $identity,
            'telegram_user' => $telegramUser,
            'telegram_user_id' => $telegramUserId,
            'verified' => $verified,
        ];
    }

    /** @return array<string, mixed> */
    private function settingsPanel(Workspace $workspace, IntegrationSetting $setting, ?UserExternalIdentity $currentIdentity = null, bool $v1 = false): array
    {
        $profile = TelegramIntegrationProfile::with('defaultAgent')
            ->where('workspace_id', $workspace->id)
            ->where('integration_setting_id', $setting->id)
            ->first();
        $workspaceMemberIds = WorkspaceMember::where('workspace_id', $workspace->id)->pluck('user_id');
        $operations = app(TelegramOperationsService::class);

        return [
            'type' => 'settings',
            'integration_id' => $setting->id,
            'enabled' => $setting->enabled,
            'bot_username' => $profile->bot_username ?? $setting->getConfigValue('bot_username'),
            'bot_id' => $profile->bot_id ?? $setting->getConfigValue('bot_user_id'),
            'webhook_url' => $profile?->webhook_url,
            'health_status' => $profile->health_status ?? 'unknown',
            'last_health_error' => $profile?->last_health_error,
            'last_health_checked_at' => $profile?->last_health_checked_at,
            'pending_update_count' => $profile?->pending_update_count,
            'command_sync_status' => $profile?->command_sync_status,
            'profile_sync_status' => $profile?->profile_sync_status,
            'default_mode' => $profile->default_mode ?? $setting->getConfigValue('default_mode', 'command_center'),
            'default_agent' => $profile?->defaultAgent ? [
                'id' => $profile->defaultAgent->id,
                'name' => $profile->defaultAgent->name,
            ] : null,
            'allowed_updates' => $profile->allowed_updates ?? $setting->getConfigValue('allowed_updates', []),
            'diagnostics' => $this->profileDiagnostics($profile),
            'feature_flags' => $this->telegramFeatureFlags(),
            'linked_identities_count' => UserExternalIdentity::where('provider', 'telegram')
                ->whereIn('user_id', $workspaceMemberIds)
                ->count(),
            'linked_identities' => $this->telegramIdentitySummaries($workspace, $currentIdentity),
            'conversations' => TelegramConversation::where('workspace_id', $workspace->id)
                ->where('integration_setting_id', $setting->id)
                ->whereNull('archived_at')
                ->count(),
            'recent_lanes' => $this->conversationSummaries($workspace, $setting, $v1),
            'available_agents' => $this->availableAgents($workspace),
            'operations' => $operations->metrics($setting),
            'operations_logs' => $operations->logs($setting, 6),
            'repair_candidates' => $operations->repairCandidates($setting),
        ];
    }

    /**
     * @return list<array{id: string, name: string, status: ?string}>
     */
    private function availableAgents(Workspace $workspace): array
    {
        return User::where('workspace_id', $workspace->id)
            ->where('type', 'agent')
            ->orderBy('name')
            ->get(['id', 'name', 'status'])
            ->map(fn (User $agent) => [
                'id' => $agent->id,
                'name' => $agent->name,
                'status' => $agent->status,
            ])
            ->values()
            ->all();
    }

    /**
     * @return list<array<string, mixed>>
     */
    private function profileDiagnostics(?TelegramIntegrationProfile $profile): array
    {
        $diagnostics = $profile?->getAttribute('capabilities')['diagnostics'] ?? [];

        return collect(is_array($diagnostics) ? $diagnostics : [])
            ->filter(fn ($diagnostic) => is_array($diagnostic))
            ->map(fn (array $diagnostic) => [
                'code' => (string) ($diagnostic['code'] ?? 'unknown'),
                'severity' => (string) ($diagnostic['severity'] ?? 'info'),
                'message' => Str::limit((string) ($diagnostic['message'] ?? ''), 300),
            ])
            ->values()
            ->all();
    }

    /**
     * @return array<string, bool>
     */
    private function telegramFeatureFlags(): array
    {
        return [
            'experience_layer' => (bool) config('telegram.experience_layer'),
            'legacy_webhook_enabled' => (bool) config('telegram.legacy_webhook_enabled'),
            'private_topics_enabled' => (bool) config('telegram.private_topics_enabled'),
            'media_ingestion_enabled' => (bool) config('telegram.media_ingestion_enabled'),
            'draft_streaming_enabled' => (bool) config('telegram.draft_streaming_enabled'),
            'mini_app_enabled' => (bool) config('telegram.mini_app_enabled'),
            'group_observer_enabled' => (bool) config('telegram.group_observer_enabled'),
            'guest_mode_enabled' => (bool) config('telegram.guest_mode_enabled'),
        ];
    }

    /**
     * @return list<array<string, mixed>>
     */
    private function conversationSummaries(Workspace $workspace, IntegrationSetting $setting, bool $v1): array
    {
        return TelegramConversation::with(['channel:id,name', 'defaultAgent:id,name'])
            ->where('workspace_id', $workspace->id)
            ->where('integration_setting_id', $setting->id)
            ->whereNull('archived_at')
            ->latest('last_seen_at')
            ->limit(10)
            ->get()
            ->map(fn (TelegramConversation $conversation) => [
                'id' => $conversation->id,
                'chat_id' => $conversation->chat_id,
                'chat_type' => $conversation->chat_type,
                'title' => $conversation->title,
                'topic_id' => $conversation->topic_id,
                'direct_messages_topic_id' => $conversation->direct_messages_topic_id,
                'mode' => $conversation->mode,
                'observed_context_enabled' => $conversation->observed_context_enabled,
                'channel' => $conversation->channel?->name,
                'default_agent' => $v1 && $conversation->defaultAgent
                    ? ['id' => $conversation->defaultAgent->id, 'name' => $conversation->defaultAgent->name]
                    : $conversation->defaultAgent?->name,
                'last_seen_at' => $conversation->last_seen_at,
            ])
            ->values()
            ->all();
    }

    /**
     * @param  LaunchContext  $context
     * @return array<string, mixed>
     */
    private function identityPanel(Workspace $workspace, array $context): array
    {
        $identity = $context['identity'];
        $telegramUser = $context['telegram_user'];

        return [
            'type' => 'identity',
            'workspace' => [
                'id' => $workspace->id,
                'name' => $workspace->name,
            ],
            'user' => [
                'id' => $identity->user->id,
                'name' => $identity->user->name,
                'role' => $identity->user->currentWorkspaceRole($workspace),
            ],
            'telegram' => [
                'user_id' => $identity->external_id,
                'username' => $telegramUser['username'] ?? null,
                'display_name' => $identity->display_name,
            ],
        ];
    }

    /**
     * Return Telegram identity links visible to the current workspace.
     *
     * OpenCompany's identity table is global by provider/external id, so the
     * Mini App deliberately intersects links through workspace membership
     * before showing or mutating them. This prevents an admin in one workspace
     * from discovering or revoking a Telegram link that belongs only elsewhere.
     *
     * @return list<array<string, mixed>>
     */
    private function telegramIdentitySummaries(Workspace $workspace, ?UserExternalIdentity $currentIdentity = null): array
    {
        $memberships = WorkspaceMember::where('workspace_id', $workspace->id)
            ->get(['user_id', 'role'])
            ->keyBy('user_id');

        return UserExternalIdentity::with('user:id,name')
            ->where('provider', 'telegram')
            ->whereIn('user_id', $memberships->keys())
            ->orderBy('display_name')
            ->orderBy('external_id')
            ->get()
            ->map(fn (UserExternalIdentity $identity) => [
                'id' => $identity->id,
                'telegram_user_id' => $identity->external_id,
                'display_name' => $identity->display_name,
                'user' => [
                    'id' => $identity->user_id,
                    'name' => $identity->user?->name,
                    'role' => $memberships[$identity->user_id]?->role,
                ],
                'is_current' => $currentIdentity?->id === $identity->id,
                'can_revoke' => $currentIdentity?->id !== $identity->id,
            ])
            ->sortBy(fn (array $identity) => ($identity['is_current'] ? '0' : '1').'|'.strtolower((string) ($identity['display_name'] ?? '')).'|'.$identity['telegram_user_id'])
            ->values()
            ->all();
    }

    /** @return array<string, mixed>|null */
    private function approvalsPanel(Workspace $workspace, ?string $targetId): ?array
    {
        $query = $this->approvalQuery($workspace)->with(['requester', 'respondedBy']);

        if ($targetId) {
            $approval = (clone $query)->where('id', $targetId)->first();

            return $approval ? $this->approvalDetail($workspace, $approval) : null;
        }

        $approvals = $query
            ->where('status', 'pending')
            ->latest()
            ->limit(10)
            ->get();

        return [
            'type' => 'approval_list',
            'pending_count' => $approvals->count(),
            'items' => $approvals->map(fn (ApprovalRequest $approval) => [
                'id' => $approval->id,
                'title' => $approval->title,
                'type' => $approval->type,
                'requester' => $approval->requester?->name,
                'amount' => $approval->amount,
                'audit_id' => Str::limit($approval->id, 12, ''),
            ])->values(),
        ];
    }

    /** @return array<string, mixed> */
    private function approvalDetail(Workspace $workspace, ApprovalRequest $approval): array
    {
        $context = $approval->tool_execution_context ?? [];

        return [
            'type' => 'approval_detail',
            'id' => $approval->id,
            'title' => $approval->title,
            'description' => $approval->description,
            'status' => $approval->status,
            'requester' => $approval->requester?->name,
            'responded_by' => $approval->respondedBy?->name,
            'responded_at' => $approval->responded_at,
            'amount' => $approval->amount,
            'tool' => $this->toolName($context),
            'arguments' => $this->argumentSummary($context['parameters'] ?? []),
            'audit_id' => Str::limit($approval->id, 12, ''),
            'web_url' => SpaLinks::workspace($workspace->slug, ['approvals', $approval->id]),
            'actions' => $approval->status === 'pending' ? ['approve', 'reject', 'open'] : ['open'],
        ];
    }

    /** @return Builder<ApprovalRequest> */
    private function approvalQuery(Workspace $workspace): Builder
    {
        return ApprovalRequest::query()->where(function (Builder $query) use ($workspace): void {
            $query->where('workspace_id', $workspace->id)
                ->orWhere(function (Builder $legacy) use ($workspace): void {
                    // Older Telegram approvals predate the workspace column.
                    // An explicit workspace always wins over relationship inference.
                    $legacy->whereNull('workspace_id')->where(fn (Builder $relations) => $relations
                        ->whereHas('channel', fn (Builder $channel) => $channel->where('workspace_id', $workspace->id))
                        ->orWhere(fn (Builder $withoutChannel) => $withoutChannel->whereNull('channel_id')
                            ->whereHas('requester', fn (Builder $requester) => $requester->where('workspace_id', $workspace->id))));
                });
        });
    }

    /**
     * Resolve an approval from the signed Mini App session and apply the same
     * decision semantics as the web API and Telegram callback buttons. The
     * client can suggest an approval id, but the server rechecks workspace scope,
     * pending state, responder identity, and the approval execution side effects.
     *
     * @param  LaunchContext  $context
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function setMiniAppApprovalDecision(Workspace $workspace, array $context, array $data): array
    {
        $approvalId = (string) ($data['approval_id'] ?? '');
        if ($approvalId === '') {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_approval_not_found',
            ]);
        }

        $approval = $this->approvalQuery($workspace)
            ->with(['requester', 'respondedBy', 'channel'])
            ->where('id', $approvalId)
            ->first();

        if (! $approval) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_approval_not_found',
            ]);
        }

        if ($approval->status !== 'pending') {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_approval_already_resolved',
                'status' => $approval->status,
            ]);
        }

        $identity = $context['identity'];
        $status = $data['action'] === 'approve_approval' ? 'approved' : 'rejected';
        $approvalService = app(ApprovalExecutionService::class);
        $responder = User::query()->find($identity->user_id);
        try {
            $resolved = $approvalService->resolve($approval, $status, $responder);
        } catch (ApprovalResolutionDenied $denied) {
            // Policy refusal happens before the pending claim: nothing executed.
            throw new TelegramMiniAppFailure(403, [
                'error' => $denied->reason,
                'message' => $denied->getMessage(),
            ]);
        }

        if (! $resolved) {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_approval_already_resolved',
                'status' => $approval->status,
            ]);
        }

        return [
            'approval' => $this->approvalDetail($workspace, $approval->fresh(['requester', 'respondedBy'])),
        ];
    }

    /** Only a literal launch prefix is accepted by the legacy short-ID links. */
    private function idPrefix(string $value): string
    {
        return strtr($value, ['!' => '!!', '%' => '!%', '_' => '!_']).'%';
    }

    /** @return array<string, mixed>|null */
    private function tasksPanel(Workspace $workspace, ?string $targetId): ?array
    {
        if ($targetId) {
            $task = Task::with(['agent', 'requester', 'channel', 'steps'])
                ->where('workspace_id', $workspace->id)
                ->whereRaw("CAST(id AS text) LIKE ? ESCAPE '!'", [$this->idPrefix($targetId)])
                ->first();

            if (! $task) {
                return null;
            }

            return $this->taskDetail($workspace, $task);
        }

        $tasks = Task::with('agent')
            ->where('workspace_id', $workspace->id)
            ->latest()
            ->limit(12)
            ->get();

        return [
            'type' => 'task_list',
            'active_count' => Task::where('workspace_id', $workspace->id)->whereIn('status', [Task::STATUS_ACTIVE, Task::STATUS_PAUSED])->count(),
            'pending_count' => Task::where('workspace_id', $workspace->id)->where('status', Task::STATUS_PENDING)->count(),
            'failed_count' => Task::where('workspace_id', $workspace->id)->where('status', Task::STATUS_FAILED)->count(),
            'items' => $tasks->map(fn (Task $task) => [
                'id' => $task->id,
                'title' => $task->title,
                'status' => $task->status,
                'priority' => $task->priority,
                'agent' => $task->agent?->name,
                'source' => $task->source,
                'updated_at' => $task->updated_at,
            ])->values(),
        ];
    }

    /** @return array<string, mixed> */
    private function taskDetail(Workspace $workspace, Task $task): array
    {
        $steps = $task->steps;
        $currentStep = $steps
            ->first(fn (TaskStep $step) => $step->status === TaskStep::STATUS_IN_PROGRESS)
            ?: $steps->last();

        $startedAt = $task->started_at ?: $task->created_at;
        $finishedAt = $task->completed_at ?: now();

        return [
            'type' => 'task_detail',
            'id' => $task->id,
            'title' => $task->title,
            'description' => $task->description ? Str::limit($task->description, 500) : null,
            'status' => $task->status,
            'priority' => $task->priority,
            'agent' => $task->agent?->name,
            'requester' => $task->requester?->name,
            'channel' => $task->channel?->name,
            'source' => $task->source,
            'created_at' => $task->created_at,
            'started_at' => $task->started_at,
            'completed_at' => $task->completed_at,
            'elapsed_seconds' => $startedAt ? max(0, $startedAt->diffInSeconds($finishedAt)) : null,
            'web_url' => SpaLinks::workspace($workspace->slug, ['tasks', $task->id]),
            'step_counts' => [
                'total' => $steps->count(),
                'pending' => $steps->where('status', TaskStep::STATUS_PENDING)->count(),
                'in_progress' => $steps->where('status', TaskStep::STATUS_IN_PROGRESS)->count(),
                'completed' => $steps->where('status', TaskStep::STATUS_COMPLETED)->count(),
                'skipped' => $steps->where('status', TaskStep::STATUS_SKIPPED)->count(),
            ],
            'current_step' => $currentStep ? $this->taskStepSummary($currentStep) : null,
            'steps' => $steps
                ->take(20)
                ->map(fn (TaskStep $step) => $this->taskStepSummary($step))
                ->values(),
            'context' => $this->argumentSummary($task->context ?? []),
            'result' => $this->argumentSummary($task->result ?? []),
            'actions' => $this->taskActions($task),
        ];
    }

    /** @return array<string, mixed> */
    private function taskStepSummary(TaskStep $step): array
    {
        return [
            'id' => $step->id,
            'description' => Str::limit($step->description, 280),
            'status' => $step->status,
            'type' => $step->step_type,
            'started_at' => $step->started_at,
            'completed_at' => $step->completed_at,
            'metadata' => $this->argumentSummary($step->metadata ?? []),
        ];
    }

    /**
     * @return list<string>
     */
    private function taskActions(Task $task): array
    {
        return match ($task->status) {
            Task::STATUS_ACTIVE, Task::STATUS_PENDING => ['pause', 'cancel', 'open'],
            Task::STATUS_PAUSED => ['resume', 'cancel', 'open'],
            default => ['open'],
        };
    }

    /**
     * Mini App task controls intentionally mirror the workspace task API's
     * lifecycle transitions while adding Telegram-specific scoping and state
     * guards. Telegram init data identifies a linked workspace member, but the
     * task still has to be reloaded from the requested workspace before any
     * mutation happens.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function setMiniAppTaskLifecycle(Workspace $workspace, array $data): array
    {
        $taskId = (string) ($data['task_id'] ?? $data['target_id'] ?? '');
        if ($taskId === '') {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_task_not_found',
            ]);
        }

        $task = Task::with(['agent', 'requester', 'channel', 'steps'])
            ->where('workspace_id', $workspace->id)
            ->whereRaw("CAST(id AS text) LIKE ? ESCAPE '!'", [$this->idPrefix($taskId)])
            ->first();

        if (! $task) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_task_not_found',
            ]);
        }

        $action = (string) $data['action'];
        $allowed = match ($action) {
            'pause_task' => in_array($task->status, [Task::STATUS_PENDING, Task::STATUS_ACTIVE], true),
            'resume_task' => $task->status === Task::STATUS_PAUSED,
            'cancel_task' => ! in_array($task->status, [Task::STATUS_COMPLETED, Task::STATUS_FAILED, Task::STATUS_CANCELLED], true),
            default => false,
        };

        if (! $allowed) {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_invalid_task_transition',
                'status' => $task->status,
            ]);
        }

        $task = app(ManageTasks::class)->transition($task->id, match ($action) {
            'pause_task' => 'pause',
            'resume_task' => 'resume',
            'cancel_task' => 'cancel',
            default => throw new \LogicException('Unvalidated Mini App operation.'),
        }, workspace: $workspace);

        return [
            'task' => $this->taskDetail($workspace, $task->fresh(['agent', 'requester', 'channel', 'steps'])),
        ];
    }

    /** @return array<string, mixed>|null */
    private function filesPanel(Workspace $workspace, ?string $targetId): ?array
    {
        if ($targetId) {
            $file = WorkspaceFile::with('parent')
                ->where('workspace_id', $workspace->id)
                ->where('id', $targetId)
                ->first();

            if (! $file) {
                return null;
            }

            return [
                'type' => 'file_detail',
                'id' => $file->id,
                'name' => $file->name,
                'path' => $file->getVirtualPath(),
                'is_folder' => $file->is_folder,
                'mime_type' => $file->mime_type,
                'size' => $file->size,
                'previewable' => $file->isPreviewable(),
                'download_url' => $file->is_folder ? null : "/api/files/{$file->id}/download",
                'source' => $file->metadata['source'] ?? null,
            ];
        }

        $files = WorkspaceFile::where('workspace_id', $workspace->id)
            ->latest()
            ->limit(20)
            ->get();

        return [
            'type' => 'file_list',
            'total_count' => WorkspaceFile::where('workspace_id', $workspace->id)->count(),
            'items' => $files->map(fn (WorkspaceFile $file) => [
                'id' => $file->id,
                'name' => $file->name,
                'is_folder' => $file->is_folder,
                'mime_type' => $file->mime_type,
                'size' => $file->size,
                'previewable' => $file->isPreviewable(),
                'source' => $file->metadata['source'] ?? null,
            ])->values(),
        ];
    }

    /**
     * Return a compact Mini App document picker/detail surface.
     *
     * Telegram chat cards intentionally stay terse, but the Mini App can expose
     * enough document metadata for phone-side inspection before jumping to the
     * full web editor. The query is still workspace-scoped and never returns
     * document permission internals, system flags beyond a boolean marker, or
     * content outside the selected document.
     */
    /** @return array<string, mixed>|null */
    private function docsPanel(Workspace $workspace, ?string $targetId, ?User $actor): ?array
    {
        if ($targetId) {
            $document = Document::with(['parent:id,title', 'author:id,name'])
                ->where('workspace_id', $workspace->id)
                ->where(fn ($query) => $query->where('id', $targetId)->orWhere('id', 'like', $targetId.'%'))
                ->first();

            if (! $document || ($actor && ! $this->authorization->allows($actor, 'document.read', $document, workspace: $workspace))) {
                return null;
            }

            return [
                'type' => 'document_detail',
                'id' => $document->id,
                'title' => $document->title,
                'is_folder' => $document->is_folder,
                'is_system' => $document->is_system,
                'parent' => $document->parent?->title,
                'author' => $document->author?->name,
                'content_format' => $document->content_format ?? 'markdown',
                'content_excerpt' => $document->is_folder ? null : Str::limit(strip_tags((string) $document->content), 1200),
                'children_count' => $document->children()->count(),
                'attachments_count' => $document->attachments()->count(),
                'comments_count' => $document->comments()->count(),
                'updated_at' => $document->updated_at,
                'web_url' => SpaLinks::workspace($workspace->slug, ['docs'], ['document' => $document->id]),
                'actions' => ['open'],
            ];
        }

        $query = Document::forWorkspace($workspace)->with(['parent:id,title', 'author:id,name'])->latest();
        if ($actor === null) {
            $totalCount = (clone $query)->count();
            $folderCount = (clone $query)->where('is_folder', true)->count();
            $documents = $query->limit(20)->get();
        } else {
            $totalCount = 0;
            $folderCount = 0;
            $documents = new \Illuminate\Database\Eloquent\Collection;
            $query->orderByDesc('id')->chunk(100, function ($batch) use ($workspace, $actor, &$documents, &$totalCount, &$folderCount): void {
                $decisions = $this->authorization->decideMany($actor, 'document.read', $this->facts->documents($workspace, $batch), $workspace);
                $visible = $batch->filter(fn (Document $document) => ($decisions[(string) $document->id] ?? null)?->allowed());
                $totalCount += $visible->count();
                $folderCount += $visible->where('is_folder', true)->count();
                $documents = $documents->concat($visible->take(20 - $documents->count()));
            });
        }

        return [
            'type' => 'document_list',
            'total_count' => $totalCount,
            'folder_count' => $folderCount,
            'items' => $documents->map(fn (Document $document) => [
                'id' => $document->id,
                'title' => $document->title,
                'is_folder' => $document->is_folder,
                'is_system' => $document->is_system,
                'parent' => $document->parent?->title,
                'author' => $document->author?->name,
                'type' => $document->is_folder ? 'folder' : ($document->content_format ?? 'document'),
                'updated_at' => $document->updated_at,
            ])->values(),
        ];
    }

    /** @return array<string, mixed>|null */
    private function routinePanel(Workspace $workspace, ?string $targetId): ?array
    {
        $query = Routine::with('agent')
            ->where('workspace_id', $workspace->id);

        if ($targetId) {
            $routine = (clone $query)
                ->where(fn ($query) => $query
                    ->where('id', $targetId)
                    ->orWhere('id', 'like', $targetId.'%')
                    ->orWhere('name', 'like', $targetId.'%'))
                ->first();

            if (! $routine) {
                return null;
            }

            return $this->routineDetail($workspace, $routine);
        }

        $routines = $query
            ->latest()
            ->limit(20)
            ->get();

        return [
            'type' => 'routine_list',
            'active_count' => Routine::where('workspace_id', $workspace->id)->where('is_active', true)->count(),
            'failed_count' => Routine::where('workspace_id', $workspace->id)->where('consecutive_failures', '>', 0)->count(),
            'items' => $routines->map(fn (Routine $routine) => [
                'id' => $routine->id,
                'name' => $routine->name,
                'agent' => $routine->agent?->name,
                'is_active' => $routine->is_active,
                'next_run_at' => $routine->next_run_at,
                'consecutive_failures' => $routine->consecutive_failures,
            ])->values(),
        ];
    }

    /**
     * @return array<string, mixed>
     */
    private function routineDetail(Workspace $workspace, Routine $routine): array
    {
        return [
            'type' => 'routine_detail',
            'id' => $routine->id,
            'name' => $routine->name,
            'description' => $routine->description,
            'agent' => $routine->agent?->name,
            'kind' => $routine->kind,
            'version' => $routine->version,
            'notify' => $routine->notify,
            'is_active' => $routine->is_active,
            'cron_expression' => $routine->cron_expression,
            'timezone' => $routine->timezone,
            'last_run_at' => $routine->last_run_at,
            'next_run_at' => $routine->next_run_at,
            'run_count' => $routine->run_count,
            'consecutive_failures' => $routine->consecutive_failures,
            'last_error' => is_array($routine->last_result) ? Str::limit((string) ($routine->last_result['error'] ?? ''), 300) : null,
            'web_url' => SpaLinks::workspace($workspace->slug, ['routines', $routine->id, 'edit']),
            'actions' => [
                'run',
                $routine->is_active ? 'pause' : 'resume',
                'open',
            ],
            'recent_runs' => $this->routineRuns($workspace, $routine),
        ];
    }

    /**
     * @return list<array<string, mixed>>
     */
    private function routineRuns(Workspace $workspace, Routine $routine): array
    {
        return Task::with('agent')
            ->where('workspace_id', $workspace->id)
            ->where('source', Task::SOURCE_ROUTINE)
            ->whereJsonContains('context->routine_id', $routine->id)
            ->latest()
            ->limit(5)
            ->get()
            ->map(fn (Task $task) => [
                'id' => $task->id,
                'title' => $task->title,
                'status' => $task->status,
                'agent' => $task->agent?->name,
                'created_at' => $task->created_at,
                'completed_at' => $task->completed_at,
            ])
            ->values()
            ->all();
    }

    /**
     * Mini App routine controls intentionally expose only coarse lifecycle
     * actions. Raw scripts, prompts, and broad edits stay in the web app; the
     * Telegram surface can dispatch a run or toggle the schedule after the
     * signed Telegram user has been bound to the workspace.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function setMiniAppRoutineState(Workspace $workspace, array $data): array
    {
        $routine = $this->resolveMiniAppRoutine($workspace, $data);

        match ($data['action']) {
            'run_routine' => app(ManageRoutines::class)->dispatch($routine),
            'pause_routine' => $routine->update(['is_active' => false]),
            'resume_routine' => $routine->update([
                'is_active' => true,
                'consecutive_failures' => 0,
                'next_run_at' => $routine->computeNextRunAt(),
            ]),
            default => throw new \LogicException('Unvalidated Mini App operation.'),
        };

        return ['routine' => $this->routineDetail($workspace, $routine->fresh('agent'))];
    }

    /** @param array<string, mixed> $data */
    private function resolveMiniAppRoutine(Workspace $workspace, array $data, bool $exact = false): Routine
    {
        $routineId = (string) ($data['routine_id'] ?? '');
        if ($routineId === '') {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_routine_not_found',
            ]);
        }

        $routines = Routine::with('agent')->where('workspace_id', $workspace->id);
        $routine = $exact
            ? (Str::isUuid($routineId) ? $routines->find($routineId) : null)
            : $routines->where(fn ($query) => $query
                ->whereRaw('CAST(id AS text) = ?', [$routineId])
                ->orWhereRaw('CAST(id AS text) LIKE ?', [$routineId.'%'])
                ->orWhere('name', 'like', $routineId.'%'))
                ->first();

        if (! $routine) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_routine_not_found',
            ]);
        }

        return $routine;
    }

    /** @return array<string, mixed> */
    private function notificationsPanel(Workspace $workspace, IntegrationSetting $setting): array
    {
        $subscriptions = TelegramSubscription::where('workspace_id', $workspace->id)
            ->where('integration_setting_id', $setting->id)
            ->latest()
            ->limit(30)
            ->get();

        return [
            'type' => 'notifications',
            'enabled_count' => $subscriptions->where('enabled', true)->count(),
            'items' => $subscriptions->map(fn (TelegramSubscription $subscription) => [
                'id' => $subscription->id,
                'scope_type' => $subscription->scope_type,
                'scope_id' => $subscription->scope_id,
                'event_type' => $subscription->event_type,
                'severity' => $subscription->severity,
                'schedule' => $subscription->schedule,
                'timezone' => $subscription->timezone,
                'enabled' => $subscription->enabled,
                'filters' => $subscription->filters ?? [],
            ])->values(),
        ];
    }

    /**
     * Run the Mini App's safe Telegram repair path.
     *
     * Phone-side operations deliberately exclude webhook repair because that
     * action reaches Telegram's Bot API and can replace the configured webhook.
     * The Mini App only closes expired local callback tokens and repairs local
     * conversation-to-channel mappings; full webhook resync remains in the web
     * admin operations endpoint where operators have a larger diagnostics view.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function repairMiniAppTelegramState(IntegrationSetting $setting, array $data): array
    {
        $requested = array_values(array_intersect($data['repair_actions'] ?? [], ['expire_interactions', 'repair_conversations']));
        $operations = app(TelegramOperationsService::class);

        return [
            'repair' => $operations->repairLocalState($setting, $requested),
            'metrics' => $operations->metrics($setting),
            'repair_candidates' => $operations->repairCandidates($setting),
        ];
    }

    /**
     * Revoke a workspace-scoped Telegram identity link from the Mini App.
     *
     * This is intentionally limited to non-current identities. Removing the
     * signed actor's own Telegram link would invalidate the Mini App session
     * mid-request and is better handled from the authenticated web settings
     * screen where normal browser auth can recover cleanly.
     *
     * @param  LaunchContext  $context
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function revokeMiniAppTelegramIdentity(Workspace $workspace, array $context, array $data): array
    {
        $identityId = (string) ($data['identity_id'] ?? '');
        $currentIdentity = $context['identity'];
        $memberUserIds = WorkspaceMember::where('workspace_id', $workspace->id)->pluck('user_id');
        $identity = $identityId !== ''
            ? UserExternalIdentity::where('provider', 'telegram')
                ->whereIn('user_id', $memberUserIds)
                ->where('id', $identityId)
                ->first()
            : null;

        if (! $identity) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_identity_not_found',
            ]);
        }

        if ($identity->id === $currentIdentity->id) {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_identity_self_revoke_not_allowed',
            ]);
        }

        $revoked = [
            'id' => $identity->id,
            'telegram_user_id' => $identity->external_id,
            'display_name' => $identity->display_name,
        ];
        $identity->delete();

        return [
            'revoked_identity' => $revoked,
            'linked_identities' => $this->telegramIdentitySummaries($workspace, $currentIdentity),
        ];
    }

    /**
     * Retry a failed outbound Telegram delivery from a sanitized Mini App
     * action. The caller can only reference a stored delivery row for the signed
     * workspace's Telegram integration; the stored payload decides the Bot API
     * method and target.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function retryMiniAppTelegramDelivery(IntegrationSetting $setting, array $data): array
    {
        $delivery = $this->resolveMiniAppDelivery($setting, $data);

        $operations = app(TelegramOperationsService::class);

        try {
            $delivery = $operations->retryDelivery($delivery);
        } catch (\Throwable $e) {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_delivery_retry_failed',
                'message' => Str::limit($e->getMessage(), 300),
                'data' => $this->telegramOperationsSnapshot($setting),
            ]);
        }

        return [
            'delivery' => [
                'id' => $delivery->id,
                'status' => $delivery->status,
                'attempts' => $delivery->attempts,
                'telegram_message_id' => $delivery->telegram_message_id,
            ],
            ...$this->telegramOperationsSnapshot($setting),
        ];
    }

    /**
     * Replay a failed or stale inbound Telegram receipt from durable payload
     * storage. Processed receipts intentionally stay non-replayable in the
     * domain service so the Mini App cannot duplicate already-applied events.
     *
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function replayMiniAppTelegramReceipt(IntegrationSetting $setting, array $data): array
    {
        $receipt = $this->resolveMiniAppReceipt($setting, $data);

        $operations = app(TelegramOperationsService::class);

        try {
            $receipt = $operations->replayReceipt($receipt);
        } catch (\Throwable $e) {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_receipt_replay_failed',
                'message' => Str::limit($e->getMessage(), 300),
                'data' => $this->telegramOperationsSnapshot($setting),
            ]);
        }

        return [
            'receipt' => [
                'id' => $receipt->id,
                'status' => $receipt->status,
                'retry_count' => $receipt->retry_count,
                'processed_at' => $receipt->processed_at,
            ],
            ...$this->telegramOperationsSnapshot($setting),
        ];
    }

    /** @param array<string, mixed> $data */
    private function resolveMiniAppDelivery(IntegrationSetting $setting, array $data): TelegramDelivery
    {
        $id = (string) ($data['delivery_id'] ?? '');
        $target = Str::isUuid($id)
            ? TelegramDelivery::where('workspace_id', $setting->workspace_id)
                ->where('integration_setting_id', $setting->id)->find($id)
            : null;
        if ($target === null) {
            throw new TelegramMiniAppFailure(404, ['error' => 'telegram_delivery_not_found']);
        }

        return $target;
    }

    /** @param array<string, mixed> $data */
    private function resolveMiniAppReceipt(IntegrationSetting $setting, array $data): TelegramUpdateReceipt
    {
        $id = (string) ($data['receipt_id'] ?? '');
        $target = Str::isUuid($id)
            ? TelegramUpdateReceipt::where('workspace_id', $setting->workspace_id)
                ->where('integration_setting_id', $setting->id)->find($id)
            : null;
        if ($target === null) {
            throw new TelegramMiniAppFailure(404, ['error' => 'telegram_receipt_not_found']);
        }

        return $target;
    }

    /**
     * @return array<string, mixed>
     */
    private function telegramOperationsSnapshot(IntegrationSetting $setting): array
    {
        $operations = app(TelegramOperationsService::class);

        return [
            'metrics' => $operations->metrics($setting),
            'operations_logs' => $operations->logs($setting, 6),
            'repair_candidates' => $operations->repairCandidates($setting),
        ];
    }

    /**
     * Mutating Mini App actions are intentionally narrower than the read panels.
     * Telegram init data proves only the Telegram account; every mutation still
     * rechecks OpenCompany workspace membership and requires an admin/owner role
     * because lane defaults and notification policies affect other operators in
     * shared chats and topics.
     *
     * @param  LaunchContext  $context
     */
    private function canManageTelegramSettings(array $context): bool
    {
        $identity = $context['identity'];
        $workspace = $context['workspace'];
        $role = WorkspaceMember::where('workspace_id', $workspace->id)
            ->where('user_id', $identity->user_id)
            ->value('role');

        return in_array(strtolower((string) $role), ['owner', 'admin'], true);
    }

    /**
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function setMiniAppDefaultAgent(Workspace $workspace, IntegrationSetting $setting, array $data): array
    {
        $agent = $this->resolveMiniAppAgent($workspace, (string) ($data['agent_id'] ?? ''));
        if (($data['agent_id'] ?? null) !== null && ! $agent) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_agent_not_found',
            ]);
        }

        if (! empty($data['conversation_id'])) {
            $conversation = $this->resolveMiniAppConversation($workspace, $setting, (string) $data['conversation_id']);
            if (! $conversation) {
                throw new TelegramMiniAppFailure(404, [
                    'error' => 'telegram_conversation_not_found',
                ]);
            }

            $conversation->update([
                'default_agent_id' => $agent?->id,
                'archived_at' => null,
            ]);

            return [
                'scope' => 'conversation',
                'conversation' => $this->conversationSummary($conversation->fresh(['channel:id,name', 'defaultAgent:id,name'])),
            ];
        }

        $setting->setConfigValue('default_agent_id', $agent?->id);
        $setting->save();
        $profile = $this->profileForMutation($workspace, $setting);
        $profile->update(['default_agent_id' => $agent?->id]);

        return [
            'scope' => 'workspace',
            'default_agent' => $agent ? [
                'id' => $agent->id,
                'name' => $agent->name,
            ] : null,
        ];
    }

    private function resolveMiniAppAgent(Workspace $workspace, string $agentId): ?User
    {
        if ($agentId === '') {
            return null;
        }

        return User::where('workspace_id', $workspace->id)
            ->where('type', 'agent')
            ->where('id', $agentId)
            ->first();
    }

    /**
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function setMiniAppConversationMode(Workspace $workspace, IntegrationSetting $setting, array $data): array
    {
        $conversation = $this->resolveMiniAppConversation($workspace, $setting, (string) ($data['conversation_id'] ?? ''));
        if (! $conversation) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_conversation_not_found',
            ]);
        }

        $mode = (string) ($data['mode'] ?? '');
        if (! in_array($mode, ['command_center', 'free_response', 'observed', 'ignored'], true)) {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_invalid_conversation_mode',
            ]);
        }

        $observed = array_key_exists('observed_context_enabled', $data)
            ? (bool) $data['observed_context_enabled']
            : $mode === 'observed';

        $conversation->update([
            'mode' => $mode,
            'observed_context_enabled' => $observed,
            'archived_at' => $mode === 'ignored' ? now() : null,
        ]);

        return [
            'conversation' => $this->conversationSummary($conversation->fresh(['channel:id,name', 'defaultAgent:id,name'])),
        ];
    }

    /**
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function setMiniAppNotification(Workspace $workspace, IntegrationSetting $setting, array $data): array
    {
        $conversation = $this->resolveMiniAppConversation($workspace, $setting, (string) ($data['conversation_id'] ?? ''));
        if (! $conversation) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_conversation_not_found',
            ]);
        }

        $eventType = trim((string) ($data['event_type'] ?? 'task_failed'));
        $severity = trim((string) ($data['severity'] ?? 'normal'));
        $mode = trim((string) ($data['notification_mode'] ?? 'immediate'));
        if ($eventType === '' || $severity === '' || ! in_array($mode, ['immediate', 'silent', 'digest', 'digest-only', 'batched', 'off'], true)) {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_invalid_notification_policy',
            ]);
        }

        $subscription = TelegramSubscription::firstOrNew([
            'workspace_id' => $workspace->id,
            'integration_setting_id' => $setting->id,
            'scope_type' => 'telegram_conversation',
            'scope_id' => $conversation->id,
            'event_type' => $eventType,
            'severity' => $severity,
        ]);
        $filters = $subscription->filters ?? [];
        $filters['mode'] = $mode === 'off' ? 'off' : $mode;

        $subscription->fill([
            'id' => $subscription->id ?: Str::uuid()->toString(),
            'filters' => $filters,
            'timezone' => (string) config('app.timezone', 'UTC'),
            'enabled' => $mode !== 'off' && (bool) ($data['enabled'] ?? true),
        ])->save();

        return ['subscription' => $this->subscriptionSummary($subscription->fresh())];
    }

    /**
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private function setMiniAppDigest(Workspace $workspace, IntegrationSetting $setting, array $data): array
    {
        $conversation = $this->resolveMiniAppConversation($workspace, $setting, (string) ($data['conversation_id'] ?? ''));
        if (! $conversation) {
            throw new TelegramMiniAppFailure(404, [
                'error' => 'telegram_conversation_not_found',
            ]);
        }

        $schedule = trim((string) ($data['schedule'] ?? 'daily'));
        if (! in_array($schedule, ['daily', 'weekly', 'off'], true)) {
            throw new TelegramMiniAppFailure(422, [
                'error' => 'telegram_invalid_digest_schedule',
            ]);
        }

        $subscription = TelegramSubscription::firstOrNew([
            'workspace_id' => $workspace->id,
            'integration_setting_id' => $setting->id,
            'scope_type' => 'telegram_conversation',
            'scope_id' => $conversation->id,
            'event_type' => 'workspace_digest',
            'severity' => 'normal',
        ]);

        $filters = $subscription->filters ?? [];
        $time = (string) ($data['time'] ?? '');
        if ($time !== '') {
            if (! preg_match('/^(?:[01]\d|2[0-3]):[0-5]\d$/', $time)) {
                throw new TelegramMiniAppFailure(422, [
                    'error' => 'telegram_invalid_digest_time',
                ]);
            }
            $filters['time'] = $time;
        }

        $subscription->fill([
            'id' => $subscription->id ?: Str::uuid()->toString(),
            'filters' => $filters,
            'schedule' => $schedule === 'off' ? null : $schedule,
            'timezone' => (string) config('app.timezone', 'UTC'),
            'enabled' => $schedule !== 'off' && (bool) ($data['enabled'] ?? true),
        ])->save();

        return ['subscription' => $this->subscriptionSummary($subscription->fresh())];
    }

    private function profileForMutation(Workspace $workspace, IntegrationSetting $setting): TelegramIntegrationProfile
    {
        $profile = TelegramIntegrationProfile::firstOrNew([
            'workspace_id' => $workspace->id,
            'integration_setting_id' => $setting->id,
        ]);

        if (! $profile->exists) {
            $profile->fill([
                'id' => Str::uuid()->toString(),
                'bot_id' => $setting->getConfigValue('bot_user_id'),
                'bot_username' => $setting->getConfigValue('bot_username'),
                'capabilities' => [],
                'allowed_updates' => $setting->getConfigValue('allowed_updates', []),
                'default_mode' => $setting->getConfigValue('default_mode', 'command_center'),
                'health_status' => 'unknown',
            ])->save();
        }

        return $profile;
    }

    private function resolveMiniAppConversation(Workspace $workspace, IntegrationSetting $setting, string $conversationId): ?TelegramConversation
    {
        if (! Str::isUuid($conversationId)) {
            return null;
        }

        return TelegramConversation::with(['channel:id,name', 'defaultAgent:id,name'])
            ->where('workspace_id', $workspace->id)
            ->where('integration_setting_id', $setting->id)
            ->where('id', $conversationId)
            ->first();
    }

    /**
     * @return array<string, mixed>
     */
    private function conversationSummary(TelegramConversation $conversation): array
    {
        return [
            'id' => $conversation->id,
            'chat_id' => $conversation->chat_id,
            'chat_type' => $conversation->chat_type,
            'title' => $conversation->title,
            'topic_id' => $conversation->topic_id,
            'direct_messages_topic_id' => $conversation->direct_messages_topic_id,
            'mode' => $conversation->mode,
            'observed_context_enabled' => $conversation->observed_context_enabled,
            'archived_at' => $conversation->archived_at,
            'channel' => $conversation->channel?->name,
            'default_agent' => $conversation->defaultAgent ? [
                'id' => $conversation->defaultAgent->id,
                'name' => $conversation->defaultAgent->name,
            ] : null,
        ];
    }

    /**
     * @return array<string, mixed>
     */
    private function subscriptionSummary(TelegramSubscription $subscription): array
    {
        return [
            'id' => $subscription->id,
            'scope_type' => $subscription->scope_type,
            'scope_id' => $subscription->scope_id,
            'event_type' => $subscription->event_type,
            'severity' => $subscription->severity,
            'schedule' => $subscription->schedule,
            'timezone' => $subscription->timezone,
            'enabled' => $subscription->enabled,
            'filters' => $subscription->filters ?? [],
        ];
    }

    /**
     * @param  array<string, mixed>  $context
     */
    private function toolName(array $context): string
    {
        $tool = $context['tool_slug'] ?? $context['tool'] ?? null;

        return is_string($tool) && $tool !== '' ? $tool : 'opencompany_action';
    }

    /** @return array<string, string> */
    private function argumentSummary(mixed $parameters): array
    {
        if (! is_array($parameters) || $parameters === []) {
            return [];
        }

        return collect($parameters)
            ->take(12)
            ->mapWithKeys(fn ($value, $key) => [(string) $key => $this->summarizeArgumentValue((string) $key, $value)])
            ->all();
    }

    private function summarizeArgumentValue(string $key, mixed $value): string
    {
        if (preg_match('/(secret|token|password|credential|api[_-]?key)/i', $key)) {
            return '[redacted]';
        }

        if (is_bool($value)) {
            return $value ? 'true' : 'false';
        }

        if (is_scalar($value) || $value === null) {
            return Str::limit((string) $value, 200);
        }

        return is_array($value) ? '[array:'.count($value).']' : '['.get_debug_type($value).']';
    }

    private function belongsToWorkspace(string $userId, Workspace $workspace): bool
    {
        return WorkspaceMember::where('workspace_id', $workspace->id)
            ->where('user_id', $userId)
            ->exists();
    }
}
