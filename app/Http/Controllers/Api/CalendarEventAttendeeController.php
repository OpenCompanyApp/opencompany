<?php

namespace App\Http\Controllers\Api;

use App\Domain\Calendar\Application\ManageCalendarAttendees;
use App\Domain\Calendar\Application\ManageCalendarEvents;
use App\Http\Controllers\Controller;
use App\Models\CalendarEventAttendee;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Legacy attendee routes delegate scoped mutations to the calendar application. */
class CalendarEventAttendeeController extends Controller
{
    public function __construct(private ManageCalendarEvents $events, private ManageCalendarAttendees $attendees) {}

    public function store(Request $request, string $eventId): CalendarEventAttendee
    {
        $event = $this->events->show(workspace(), $eventId);
        $validated = $request->validate(['userId' => 'required|string|exists:users,id']);

        return $this->attendees->add(workspace(), $event, $validated['userId']);
    }

    public function update(Request $request, string $eventId, string $attendeeId): CalendarEventAttendee
    {
        $event = $this->events->show(workspace(), $eventId);
        $attendee = $this->attendees->find($event, $attendeeId);
        $validated = $request->validate(['status' => 'required|in:pending,accepted,declined,tentative']);

        return $this->attendees->respond($attendee, $validated['status']);
    }

    public function destroy(string $eventId, string $attendeeId): JsonResponse
    {
        $this->attendees->find($this->events->show(workspace(), $eventId), $attendeeId)->delete();

        return response()->json(['success' => true]);
    }
}
