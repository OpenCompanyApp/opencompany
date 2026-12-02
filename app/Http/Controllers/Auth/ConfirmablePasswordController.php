<?php

namespace App\Http\Controllers\Auth;

use App\Domain\Accounts\Application\AccountSessions;
use App\Http\Controllers\Controller;
use Illuminate\Http\RedirectResponse;
use Illuminate\Http\Request;
use Inertia\Inertia;
use Inertia\Response;

class ConfirmablePasswordController extends Controller
{
    /**
     * Show the confirm password view.
     */
    public function show(): Response
    {
        return Inertia::render('Auth/ConfirmPassword');
    }

    /**
     * Confirm the user's password.
     */
    public function store(Request $request, AccountSessions $sessions): RedirectResponse
    {
        $validated = $request->validate(['password' => ['required', 'string']]);
        $sessions->confirm($request, $validated['password']);

        return redirect()->intended(route('home', absolute: false));
    }
}
