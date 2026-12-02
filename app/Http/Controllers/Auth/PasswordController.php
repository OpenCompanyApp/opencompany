<?php

namespace App\Http\Controllers\Auth;

use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Controllers\Controller;
use Illuminate\Http\RedirectResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\Rules\Password;

class PasswordController extends Controller
{
    /**
     * Update the user's password.
     */
    public function update(Request $request, HumanAccounts $accounts): RedirectResponse
    {
        $validated = $request->validate([
            'current_password' => ['required', 'current_password'],
            'password' => ['required', Password::defaults(), 'confirmed'],
        ]);

        $accounts->changePassword($request->user(), $validated['password']);

        return back();
    }
}
