<?php

namespace App\Http\Resources\V1\FilesCalendar;

use App\Domain\Calendar\Application\ManageCalendarFeeds;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Http\Request;

/** Personal calendar subscription. The URL itself is the subscription credential. */
class CalendarFeedResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        return [
            'id' => (string) $this->resource->id,
            'name' => $this->resource->name,
            'url' => app(ManageCalendarFeeds::class)->url($this->resource),
            'created_at' => self::timestamp($this->resource->created_at),
        ];
    }
}
