<?php

namespace App\Http\Controllers\Api\V1\FilesCalendar;

use App\Domain\Calendar\Application\ManageCalendarAttendees;
use App\Domain\Calendar\Application\ManageCalendarEvents;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\FilesCalendar\AddAttendeeRequest;
use App\Http\Requests\V1\FilesCalendar\UpdateAttendeeRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\FilesCalendar\CalendarAttendeeResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

/** Exposes attendees through their workspace-scoped event. */
class CalendarAttendeeController
{
    public function __construct(private ManageCalendarEvents $events, private ManageCalendarAttendees $attendees) {}

    public function index(CursorRequest $request, string $workspace, string $event): CursorResourceCollection
    {
        $parent = $this->events->show(workspace(), $event);
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && Str::isUuid($id)]);
        $page = $parent->attendees()->with('user')->orderBy('id')->cursorPaginate($request->limit(), cursor: $cursor);

        return new CursorResourceCollection($page, CalendarAttendeeResource::class);
    }

    public function store(AddAttendeeRequest $request, string $workspace, string $event): JsonResponse
    {
        $attendee = $this->attendees->add(workspace(), $this->events->show(workspace(), $event), $request->validated('user_id'));

        return (new CalendarAttendeeResource($attendee))->response()->setStatusCode($attendee->wasRecentlyCreated ? 201 : 200);
    }

    public function show(EmptyRequest $request, string $workspace, string $event, string $attendee): CalendarAttendeeResource
    {
        return new CalendarAttendeeResource($this->attendees->find($this->events->show(workspace(), $event), $attendee));
    }

    public function update(UpdateAttendeeRequest $request, string $workspace, string $event, string $attendee): CalendarAttendeeResource
    {
        $model = $this->attendees->find($this->events->show(workspace(), $event), $attendee);

        return new CalendarAttendeeResource($this->attendees->respond($model, $request->validated('status')));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $event, string $attendee): Response
    {
        $this->attendees->find($this->events->show(workspace(), $event), $attendee)->delete();

        return response()->noContent();
    }
}
