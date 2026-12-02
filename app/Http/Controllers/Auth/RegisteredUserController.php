<?php

namespace App\Http\Controllers\Auth;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Controllers\Controller;
use App\Models\User;
use Illuminate\Http\RedirectResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\Rules;
use Inertia\Inertia;
use Inertia\Response;

class RegisteredUserController extends Controller
{
    /**
     * Display the registration view.
     * Only allowed during first-time setup (no workspaces exist yet).
     */
    public function create(HumanAccounts $accounts): Response
    {
        // If any workspace exists, registration is invite-only — redirect to login
        if (! $accounts->registrationOpen()) {
            return Inertia::render('Auth/Login', [
                'status' => 'Registration is invite-only. Please ask an admin for an invitation.',
            ]);
        }

        return Inertia::render('Auth/Register');
    }

    /**
     * Handle an incoming registration request.
     * Only allowed before a workspace exists.
     *
     * @throws \Illuminate\Validation\ValidationException
     */
    public function store(Request $request, HumanAccounts $accounts, AccountSessions $sessions): RedirectResponse
    {
        if (! $accounts->registrationOpen()) {
            abort(403, 'Registration is invite-only.');
        }

        $validated = $request->validate([
            'name' => 'required|string|max:255',
            'email' => 'required|string|lowercase|email|max:255|unique:'.User::class,
            'password' => ['required', 'confirmed', Rules\Password::defaults()],
        ]);

        $user = $accounts->create($validated['name'], $validated['email'], $validated['password']);
        $accounts->registered($user);
        $sessions->start($request, $user);

        return redirect()->route('setup');
    }
}
