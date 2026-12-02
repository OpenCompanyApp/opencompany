<?php

namespace App\Http\Controllers\Api\V1\FilesCalendar;

use Illuminate\Http\JsonResponse;
use App\Http\Api\V1\IdempotentReplay;
use App\Domain\Calendar\Application\FetchCalendarIcs;
use App\Domain\Calendar\Application\ManageCalendarEvents;
use App\Http\Requests\V1\FilesCalendar\ImportCalendarFileRequest;
use App\Http\Requests\V1\FilesCalendar\ImportCalendarUrlRequest;
use App\Http\Requests\V1\FilesCalendar\ListCalendarEventsRequest;
use App\Http\Resources\V1\FilesCalendar\CalendarImportResource;
use Illuminate\Http\Response;

 /** Transfers workspace events as iCalendar without exposing storage or fetch details. */
class CalendarTransferController
{
    public function __construct(private ManageCalendarEvents $calendar) {}

    public function export(ListCalendarEventsRequest $request): Response
    {
        [$start, $end] = $request->window();

        return response($this->calendar->exportIcs(workspace(), $start, $end), 200, [
            'Content-Type' => 'text/calendar; charset=utf-8',
            'Content-Disposition' => 'attachment; filename="calendar.ics"',
        ]);
    }

    public function importFile(ImportCalendarFileRequest $request): JsonResponse
    {
        return app(IdempotentReplay::class)->run($request, function () use ($request): JsonResponse {
            $contents = $request->validated('file')->get();
            $events = $this->calendar->importIcsContent(workspace(), $request->actor(), $contents);

            return (new CalendarImportResource($events->count()))->response();
        });
    }

    public function importUrl(ImportCalendarUrlRequest $request, FetchCalendarIcs $fetcher): JsonResponse
    {
        return app(IdempotentReplay::class)->run($request, function () use ($request, $fetcher): JsonResponse {
            $events = $this->calendar->importIcsContent(workspace(), $request->actor(), $fetcher->fetch($request->validated('url')));

            return (new CalendarImportResource($events->count()))->response();
        });
    }
}
