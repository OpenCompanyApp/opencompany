<?php

namespace App\Domain\Files\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Support\Str;

/** Rechecks workspace access after the HTTP edge verifies a grant signature. Each area also checks its resource policy. */
final class RedeemDownloadGrant
{
    public function __construct(private AuthorizationService $authorization) {}

    /** @return array{Workspace, User} Current membership and issuer encoded in the signed URL. */
    public function issuer(string $workspace, string $actor): array
    {
        abort_unless(Str::isUuid($workspace), 404);
        $user = User::query()->findOrFail($actor);
        abort_unless($user->isHuman(), 404);

        $tenant = Workspace::query()->whereKey($workspace)
            ->whereHas('members', fn ($members) => $members->whereKey($user->id))
            ->firstOrFail();
        $this->authorization->authorize($user, 'workspace.read', $tenant, workspace: $tenant);

        return [$tenant, $user];
    }
}
