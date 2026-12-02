<?php

namespace App\Domain\Collaboration\Application;

use App\Domain\Accounts\Application\HumanAccounts;
use App\Models\User;
use App\Models\WorkspaceInvitation;
use App\Models\WorkspaceMember;
use App\Services\HumanAvatarService;
use Carbon\CarbonInterface;
use Illuminate\Support\Facades\DB;
use Symfony\Component\HttpKernel\Exception\AccessDeniedHttpException;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/** Resolves invitation tokens and atomically exchanges one token for human membership. */
class WorkspaceInvitations
{
    public function __construct(
        private readonly HumanAccounts $accounts,
        private readonly HumanAvatarService $avatars,
    ) {}

    /** Existing invitations use their issuance date, so no token migration is required. */
    public static function expiresAt(WorkspaceInvitation $invitation): CarbonInterface
    {
        return $invitation->created_at->copy()->addDays(7);
    }

    /** Resolve an active invitation without revealing whether a stale token ever existed. */
    public function findActive(string $token, bool $lock = false): WorkspaceInvitation
    {
        $invitation = WorkspaceInvitation::query()
            ->with(['workspace', 'inviter'])
            ->where('token', $token)
            ->whereNull('accepted_at')
            ->where('created_at', '>', now()->subDays(7))
            ->when($lock, fn ($query) => $query->lockForUpdate())
            ->firstOrFail();

        return $invitation;
    }

    /**
     * Consume an invitation once. A directed invitation is bound to the
     * invited email even if the caller is already signed in.
     *
     * @param  array{name?: string, password?: string}  $registration
     * @return array{User, WorkspaceInvitation}
     */
    public function accept(string $token, ?User $actor, array $registration): array
    {
        [$user, $invitation] = DB::transaction(function () use ($token, $actor, $registration): array {
            $invitation = $this->findActive($token, lock: true);
            $email = $invitation->email;

            if ($actor !== null) {
                if (! $actor->isHuman() || ($email !== null && strcasecmp((string) $actor->email, $email) !== 0)) {
                    throw new AccessDeniedHttpException('Sign in with the invited email address.');
                }
            } else {
                if ($email === null || User::query()->whereRaw('LOWER(email) = ?', [strtolower($email)])->exists()) {
                    throw new ConflictHttpException('Sign in with the invited email address to accept this invitation.');
                }

                $actor = $this->accounts->create($registration['name'], $email, $registration['password'], verified: true);
            }

            // An existing member retains their current role. The token grants
            // membership once and cannot overwrite a role set by an admin.
            WorkspaceMember::query()->firstOrCreate([
                'workspace_id' => $invitation->workspace_id,
                'user_id' => $actor->id,
            ], ['role' => $invitation->role]);
            $invitation->update(['accepted_at' => now()]);

            return [$actor, $invitation];
        }, 3);

        if ($actor === null) {
            $this->avatars->generate($user);
        }

        return [$user, $invitation];
    }
}
