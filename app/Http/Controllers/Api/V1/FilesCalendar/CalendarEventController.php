<?php

namespace App\Http\Controllers\Api\V1\FilesCalendar;

use App\Domain\Calendar\Application\ManageCalendarEvents;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\FilesCalendar\CalendarEventRequest;
use App\Http\Requests\V1\FilesCalendar\ListCalendarEventsRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\FilesCalendar\CalendarEventResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** Calendar records and range-based occurrence reads for the path workspace. */
class CalendarEventController
{
    public function __construct(private ManageCalendarEvents $calendar) {}

    public function index(ListCalendarEventsRequest $request): CursorResourceCollection
    {
        [$start, $end] = $request->window();
        $page = $this->calendar->page(
            workspace(), $start, $end, $request->validated('participant_id'),
            $request->limit(), $request->eventCursor($start !== null),
        );

        return new CursorResourceCollection($page, CalendarEventResource::class);
    }

    public function show(EmptyRequest $request, string $workspace, string $event): CalendarEventResource
    {
        return new CalendarEventResource($this->calendar->show(workspace(), $event));
    }

    public function store(CalendarEventRequest $request): JsonResponse
    {
        $input = $request->calendarFields();
        $this->calendar->authorizeCreate(workspace(), $request->actor(), $input);

        return app(IdempotentReplay::class)->run($request, function () use ($request, $input): JsonResponse {
            $event = $this->calendar->createAuthorized(workspace(), $request->actor(), $input);

            return (new CalendarEventResource($event))->response()->setStatusCode(201);
        });
    }

    public function update(CalendarEventRequest $request, string $workspace, string $event): CalendarEventResource
    {
        return new CalendarEventResource($this->calendar->updateValidated(workspace(), $request->actor(), $event, $request->calendarFields()));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $event): Response
    {
        $this->calendar->deleteAuthorized(workspace(), $request->actor(), $event);

        return response()->noContent();
    }
}
