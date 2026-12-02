<?php

namespace App\Http\Requests\V1\RoutinesDev;

use App\Http\Requests\V1\V1Request;
use Cron\CronExpression;

/** Inputs for a read-only cron calculation, evaluated in the requested timezone. */
final class SchedulePreviewRequest extends V1Request
{
    /** @return array<string, mixed> */
    public function validationData(): array
    {
        return $this->query();
    }

    /** @return array<string, mixed> */
    public function rules(): array
    {
        return [
            'cron_expression' => ['bail', 'required', 'string', 'max:255', static function ($attribute, $value, $fail): void {
                if (! CronExpression::isValidExpression($value)) {
                    $fail('The cron expression is invalid.');
                }
            }],
            'timezone' => ['sometimes', 'required', 'string', 'timezone'],
        ];
    }
}
