<?php

namespace App\Domain\Calendar\Application;

use App\Models\CalendarEvent;
use App\Models\CalendarEventAttendee;
use App\Models\Workspace;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;

/** Attendee changes inherit access and tenancy through the parent event. */
class ManageCalendarAttendees
{
    public function __construct(private ManageCalendarEvents $calendar) {}

    /** Serialize invitation and series edits on the parent event to avoid duplicates. */
    public function add(Workspace $workspace, CalendarEvent $event, string $userId): CalendarEventAttendee
    {
        $this->calendar->assertParticipant($workspace, $userId);

        return DB::transaction(function () use ($workspace, $event, $userId) {
            $event = CalendarEvent::forWorkspace($workspace)->lockForUpdate()->findOrFail($event->id);

            return $event->attendees()->firstOrCreate(['user_id' => $userId], ['status' => 'pending'])->load('user');
        });
    }

    public function find(CalendarEvent $event, string $id): CalendarEventAttendee
    {
        abort_unless(Str::isUuid($id), 404);

        return $event->attendees()->findOrFail($id);
    }

    public function respond(CalendarEventAttendee $attendee, string $status): CalendarEventAttendee
    {
        $attendee->update(['status' => $status]);

        return $attendee->load('user');
    }
}
