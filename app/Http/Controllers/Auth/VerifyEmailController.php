<?php

namespace App\Http\Controllers\Auth;

use App\Domain\Accounts\Application\SpaLinks;
use App\Http\Controllers\Controller;
use Illuminate\Foundation\Auth\EmailVerificationRequest;
use Illuminate\Http\RedirectResponse;

/** Signed email handoffs for previously issued Breeze links and new SPA links. */
class VerifyEmailController extends Controller
{
    public function __invoke(EmailVerificationRequest $request): RedirectResponse
    {
        $request->fulfill();

        return redirect()->intended(route('home', absolute: false).'?verified=1');
    }

    public function forSpa(EmailVerificationRequest $request): RedirectResponse
    {
        $request->fulfill();

        return redirect()->to(SpaLinks::path().'?verified=1');
    }
}
