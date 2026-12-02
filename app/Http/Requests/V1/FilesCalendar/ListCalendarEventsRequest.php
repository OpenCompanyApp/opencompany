<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\CursorRequest;
use Carbon\Carbon;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/** An optional bounded calendar window expands recurring series into occurrences. */
class ListCalendarEventsRequest extends CursorRequest
{
    public function rules(): array
    {
        $timestamp = ['date', 'regex:/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,6})?(Z|[+-]\d{2}:\d{2})$/D'];

        return parent::rules() + [
            'starts_at' => ['required_with:ends_at', ...$timestamp],
            'ends_at' => ['required_with:starts_at', ...$timestamp, 'after_or_equal:starts_at'],
            'participant_id' => ['sometimes', 'required', 'string', 'max:255'],
        ];
    }

    /** Series lists and occurrence lists intentionally use different ordering keys. */
    public function eventCursor(bool $occurrences): ?string
    {
        $keys = ['id' => fn (mixed $id) => is_string($id) && Str::isUuid($id)];

        return $this->cursor($occurrences ? $keys + ['start_at' => self::validTimestamp(...)] : $keys);
    }

    /** @return array{?Carbon, ?Carbon} */
    public function window(): array
    {
        if ($this->validated('starts_at') === null) {
            return [null, null];
        }

        $start = Carbon::parse($this->validated('starts_at'))->utc();
        $end = Carbon::parse($this->validated('ends_at'))->utc();
        if ($end->gt($start->copy()->addDays(366))) {
            throw ValidationException::withMessages(['ends_at' => 'The calendar window may span at most 366 days.']);
        }

        return [$start, $end];
    }
}
