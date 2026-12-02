<?php

namespace App\Http\Controllers\Auth;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Controllers\Controller;
use App\Http\Requests\Auth\LoginRequest;
use Illuminate\Http\RedirectResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Route;
use Inertia\Inertia;
use Inertia\Response;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\TooManyRequestsHttpException;

class AuthenticatedSessionController extends Controller
{
    /**
     * Display the login view.
     */
    public function create(HumanAccounts $accounts): Response|RedirectResponse
    {
        if ($accounts->setupRequired()) {
            return redirect('/setup');
        }

        return Inertia::render('Auth/Login', [
            'canResetPassword' => Route::has('password.request'),
            'status' => session('status'),
        ]);
    }

    /**
     * Handle an incoming authentication request.
     */
    public function store(LoginRequest $request, AccountSessions $sessions): RedirectResponse
    {
        try {
            $sessions->login($request, $request->validated('email'), $request->validated('password'), $request->boolean('remember'));
        } catch (TooManyRequestsHttpException $failure) {
            // Breeze displays a field error while v1 preserves HTTP 429 and Retry-After.
            throw ValidationException::withMessages(['email' => $failure->getMessage()]);
        }

        return redirect()->intended(route('home', absolute: false));
    }

    /**
     * Destroy an authenticated session.
     */
    public function destroy(Request $request, AccountSessions $sessions): RedirectResponse
    {
        $sessions->logout($request);

        return redirect('/');
    }
}
