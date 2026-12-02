<?php

namespace App\Http\Controllers\Api\V1;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Accounts\Application\HumanAccounts;
use App\Http\Requests\V1\ChangePasswordRequest;
use App\Http\Requests\V1\DeleteAccountRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\UpdateProfileRequest;
use App\Http\Resources\V1\MeResource;
use App\Http\Resources\V1\UserResource;
use Illuminate\Http\Response;

/** Reads and edits only the authenticated account, independently of workspace selection. */
class MeController
{
    public function show(EmptyRequest $request): MeResource
    {
        return new MeResource($request->actor());
    }

    public function update(UpdateProfileRequest $request, HumanAccounts $accounts): UserResource
    {
        $user = $request->actor();

        if ($accounts->updateProfile($user, $request->validated())) {
            $accounts->sendVerification($user);
        }

        return new UserResource($user);
    }

    public function changePassword(ChangePasswordRequest $request, HumanAccounts $accounts): Response
    {
        $accounts->changePassword($request->actor(), $request->validated('password'));

        return response()->noContent();
    }

    public function destroy(DeleteAccountRequest $request, AccountSessions $sessions): Response
    {
        $user = $request->actor();
        $sessions->logout($request);
        $user->delete();

        return response()->noContent();
    }
}
