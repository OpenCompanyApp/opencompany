<?php

namespace App\Http\Controllers\Auth;

use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Controllers\Controller;
use Illuminate\Http\RedirectResponse;
use Illuminate\Http\Request;

class EmailVerificationNotificationController extends Controller
{
    /**
     * Send a new email verification notification.
     */
    public function store(Request $request, HumanAccounts $accounts): RedirectResponse
    {
        if ($request->user()->hasVerifiedEmail()) {
            return redirect()->intended(route('home', absolute: false));
        }

        $accounts->sendVerification($request->user());

        return back()->with('status', 'verification-link-sent');
    }
}
