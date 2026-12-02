<?php

namespace App\Http\Controllers;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Requests\ProfileUpdateRequest;
use Illuminate\Http\RedirectResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Redirect;

class ProfileController extends Controller
{
    /**
     * Update the user's profile information.
     */
    public function update(ProfileUpdateRequest $request, HumanAccounts $accounts): RedirectResponse
    {
        $accounts->updateProfile($request->user(), $request->validated());

        $workspace = app('currentWorkspace');

        return Redirect::route('profile.edit', ['workspace_slug' => $workspace->slug]);
    }

    /**
     * Delete the user's account.
     */
    public function destroy(Request $request, AccountSessions $sessions): RedirectResponse
    {
        $request->validate([
            'password' => ['required', 'current_password'],
        ]);

        $user = $request->user();

        $sessions->logout($request);

        $user->delete();


        return Redirect::to('/');
    }
}
