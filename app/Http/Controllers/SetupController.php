<?php

namespace App\Http\Controllers;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Accounts\Application\HumanAccounts;
use App\Domain\Collaboration\Application\BootstrapWorkspace;
use App\Domain\Collaboration\Application\ProvisionWorkspace;
use App\Models\User;
use Illuminate\Http\RedirectResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Str;
use Illuminate\Validation\Rules;

/** Adapts the account/workspace setup services to the legacy web setup screen. */
class SetupController extends Controller
{
    public function store(
        Request $request, ProvisionWorkspace $workspaces, BootstrapWorkspace $bootstrap,
        HumanAccounts $accounts, AccountSessions $sessions,
    ): RedirectResponse {
        $user = $request->user();

        if ($user !== null) {
            $validated = $request->validate(['workspace_name' => 'required|string|max:255']);
            $workspace = $workspaces->create($user, $validated['workspace_name'], Str::slug($validated['workspace_name']));
        } else {
            abort_unless($accounts->setupRequired(), 403, 'Setup has already been completed.');
            $validated = $request->validate([
                'name' => 'required|string|max:255',
                'email' => 'required|string|lowercase|email|max:255|unique:'.User::class,
                'password' => ['required', 'confirmed', Rules\Password::defaults()],
                'workspace_name' => 'required|string|max:255',
            ]);

            [$user, $workspace] = $bootstrap->create(
                $validated['name'], $validated['email'], $validated['password'], $validated['workspace_name'],
            );
            $sessions->start($request, $user);
        }

        session(['current_workspace_id' => $workspace->id]);

        return redirect("/w/{$workspace->slug}");
    }
}
