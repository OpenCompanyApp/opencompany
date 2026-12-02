<?php

namespace App\Http\Controllers;

use App\Domain\Accounts\Application\SpaLinks;
use Illuminate\Foundation\Auth\EmailVerificationRequest;
use Illuminate\Http\RedirectResponse;

/** Completes signed verification for the authenticated account and reopens the SPA. */
class VerifyEmailController
{
    public function __invoke(EmailVerificationRequest $request): RedirectResponse
    {
        $request->fulfill();

        return redirect()->to(SpaLinks::path().'?verified=1');
    }
}
