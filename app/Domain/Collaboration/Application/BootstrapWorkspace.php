<?php

namespace App\Domain\Collaboration\Application;

use App\Domain\Accounts\Application\HumanAccounts;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Symfony\Component\HttpKernel\Exception\AccessDeniedHttpException;

/** Commits the first human and their workspace together before any mail or session effects. */
class BootstrapWorkspace
{
    public function __construct(
        private readonly HumanAccounts $accounts,
        private readonly ProvisionWorkspace $workspaces,
    ) {}

    /** @return array{User, Workspace} */
    public function create(string $name, string $email, string $password, string $workspaceName): array
    {
        $result = DB::transaction(function () use ($name, $email, $password, $workspaceName): array {
            // Serialize the existence check with concurrent user creation. SQLite
            // serializes writers and Laravel retries a read-to-write lock conflict.
            if (DB::getDriverName() === 'pgsql') {
                DB::statement('LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE');
            }

            if (! $this->accounts->setupRequired()) {
                throw new AccessDeniedHttpException('Setup has already been completed.');
            }

            $user = $this->accounts->create($name, $email, $password);
            $workspace = $this->workspaces->create($user, $workspaceName, Str::slug($workspaceName) ?: 'workspace');

            return [$user, $workspace];
        }, 3);

        $this->accounts->registered($result[0]);

        return $result;
    }
}
