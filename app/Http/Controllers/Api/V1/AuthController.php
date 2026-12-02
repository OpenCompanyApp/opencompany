<?php

namespace App\Http\Controllers\Api\V1;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Accounts\Application\HumanAccounts;
use App\Domain\Accounts\Application\PasswordRecovery;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\ForgotPasswordRequest;
use App\Http\Requests\V1\LoginRequest;
use App\Http\Requests\V1\PasswordRequest;
use App\Http\Requests\V1\RegisterRequest;
use App\Http\Requests\V1\ResetPasswordRequest;
use App\Http\Resources\V1\MeResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Facades\Password;
use Illuminate\Validation\ValidationException;
use Throwable;

/** Adapts the shared account and session flows to the v1 JSON contract. */
class AuthController
{
    public function csrf(EmptyRequest $request): Response
    {
        return response()->noContent();
    }

    public function login(LoginRequest $request, AccountSessions $sessions): MeResource
    {
        return new MeResource($sessions->login(
            $request, $request->validated('email'), $request->validated('password'), $request->validated('remember', false),
        ));
    }

    public function logout(EmptyRequest $request, AccountSessions $sessions): Response
    {
        $sessions->logout($request);

        return response()->noContent();
    }

    public function register(RegisterRequest $request, HumanAccounts $accounts, AccountSessions $sessions): JsonResponse
    {
        $account = $accounts->create($request->validated('name'), $request->validated('email'), $request->validated('password'));
        $accounts->registered($account);
        $sessions->start($request, $account);

        return (new MeResource($account))->response()->setStatusCode(201);
    }

    /**
     * Never surface broker status or mail failures: 202 is identical for
     * known, unknown and recently requested addresses.
     */
    public function forgotPassword(ForgotPasswordRequest $request): Response
    {
        try {
            Password::sendResetLink(['email' => $request->validated('email')]);
        } catch (Throwable $failure) {
            report($failure);
        }

        return response()->noContent(202);
    }

    public function resetPassword(ResetPasswordRequest $request, PasswordRecovery $recovery): Response
    {
        $status = $recovery->reset($request->validated());

        if ($status !== Password::PASSWORD_RESET) {
            // Use one field error for invalid tokens and addresses alike.
            throw ValidationException::withMessages(['token' => trans(Password::INVALID_TOKEN)]);
        }

        return response()->noContent();
    }

    public function confirmPassword(PasswordRequest $request, AccountSessions $sessions): Response
    {
        $sessions->confirm($request, $request->validated('password'));

        return response()->noContent();
    }

    public function sendVerification(EmptyRequest $request, HumanAccounts $accounts): Response
    {
        $accounts->sendVerification($request->actor());

        return response()->noContent(202);
    }
}
