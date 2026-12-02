<?php

namespace App\Http\Controllers\Api;

use App\Domain\Calendar\Application\ManageCalendarFeeds;
use App\Http\Controllers\Controller;
use Illuminate\Http\Response;

/** Serves the external calendar subscription using its opaque feed token. */
class CalendarFeedController extends Controller
{
    public function __construct(private readonly ManageCalendarFeeds $feeds) {}

    public function feed(string $token): Response
    {
        return response($this->feeds->render($token), 200, [
            'Content-Type' => 'text/calendar; charset=utf-8',
        ]);
    }
}
