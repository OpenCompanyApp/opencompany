<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;
use Cron\CronExpression;
use Illuminate\Support\Str;

/** Validates calendar input and adapts field names to the shared calendar service. */
class CalendarEventRequest extends V1Request
{
    public function rules(): array
    {
        $required = $this->isMethod('POST') ? ['required'] : ['sometimes', 'required'];
        $timestamp = ['date', 'regex:/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,6})?(Z|[+-]\d{2}:\d{2})$/D'];

        return [
            'title' => [...$required, 'string', 'max:255'],
            'description' => ['nullable', 'string'],
            'start_at' => [...$required, ...$timestamp],
            'end_at' => ['nullable', ...$timestamp, ...($this->has('start_at') ? ['after_or_equal:start_at'] : [])],
            'all_day' => ['sometimes', 'required', 'boolean:strict'],
            'location' => ['nullable', 'string', 'max:255'],
            'color' => ['nullable', 'in:blue,green,red,purple,yellow,orange,pink,indigo'],
            'recurrence_rule' => ['nullable', 'string', 'max:100', function ($attribute, $value, $fail) {
                if (! CronExpression::isValidExpression($value)) {
                    $fail('The recurrence rule must be a valid cron expression.');
                }
            }],
            'recurrence_end' => ['nullable', ...$timestamp],
            'attendee_ids' => ['sometimes', 'array', 'list', 'max:100'],
            'attendee_ids.*' => ['required', 'string', 'max:255', 'distinct'],
        ];
    }

    /**
     * Keep ISO 8601 instants in UTC before storing in timezone-less database columns.
     *
     * @return array<string, mixed>
     */
    public function calendarFields(): array
    {
        $input = [];
        foreach ($this->validated() as $key => $value) {
            if ($value !== null && in_array($key, ['start_at', 'end_at', 'recurrence_end'], true)) {
                $value = \Carbon\Carbon::parse($value)->utc()->format('Y-m-d H:i:s');
            }
            $input[Str::camel($key)] = $value;
        }

        return $input;
    }
}
