<?php

namespace App\Http\Controllers\Api;

use App\Domain\Calendar\Application\ManageCalendarFeeds;
use App\Http\Controllers\Controller;
use Illuminate\Http\Response;

/** Serves the external calendar subscription using its opaque feed token. */
class CalendarFeedController extends Controller
{
    public function feed(string $token, ManageCalendarFeeds $feeds): Response
    {
        return response($feeds->render($token), 200, [
            'Content-Type' => 'text/calendar; charset=utf-8',
        ]);
    }
}
