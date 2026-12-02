<?php

namespace App\Http\Resources\V1\FilesCalendar;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** RSVP and public identity scoped through the parent calendar event. */
class CalendarAttendeeResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => (string) $this->resource->id,
            'user_id' => (string) $this->resource->user_id,
            'status' => $this->resource->status,
            'user' => $this->resource->user ? new ActorResource($this->resource->user) : null,
        ];
    }
}
