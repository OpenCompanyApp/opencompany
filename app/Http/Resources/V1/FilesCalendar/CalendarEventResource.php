<?php

namespace App\Http\Resources\V1\FilesCalendar;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Calendar record or virtual occurrence. Occurrences retain their series ID. */
class CalendarEventResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $event = $this->resource;

        return [
            'id' => (string) $event->id,
            'title' => $event->title,
            'description' => $event->description,
            'start_at' => self::timestamp($event->start_at),
            'end_at' => self::timestamp($event->end_at),
            'all_day' => $event->all_day,
            'location' => $event->location,
            'color' => $event->color,
            'recurrence_rule' => $event->recurrence_rule,
            'recurrence_end' => self::timestamp($event->recurrence_end),
            'is_occurrence' => (bool) $event->getAttribute('is_recurrence_instance'),
            'creator_id' => $event->created_by,
            'creator' => $event->creator ? new ActorResource($event->creator) : null,
            'attendees' => CalendarAttendeeResource::collection($event->attendees),
            'created_at' => self::timestamp($event->created_at),
            'updated_at' => self::timestamp($event->updated_at),
        ];
    }
}
