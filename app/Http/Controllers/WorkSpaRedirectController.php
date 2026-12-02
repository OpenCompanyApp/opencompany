<?php

namespace App\Http\Controllers;

use App\Domain\Accounts\Application\SpaLinks;
use Illuminate\Http\Request;
use Inertia\Inertia;
use Symfony\Component\HttpFoundation\Response;

/** Moves legacy work bookmarks and in-app navigation onto the standalone SPA. */
class WorkSpaRedirectController
{
    public function __invoke(Request $request): Response
    {
        // Preserve the original query bytes, including repeated parameters.
        // Old Inertia clients need a location response to leave their SPA
        // shell. Bookmark navigation receives the normal 302 from location().
        return Inertia::location(SpaLinks::path($request->getRequestUri()));
    }
}
