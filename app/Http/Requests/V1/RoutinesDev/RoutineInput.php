<?php

namespace App\Http\Requests\V1\RoutinesDev;

use App\Http\Requests\V1\V1Request;
use App\Models\Routine;
use Cron\CronExpression;
use Illuminate\Validation\Rule;

/** Validates the writable definition. Assignment is resolved in the tenant separately. */
final class RoutineInput extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        $create = $this->isMethod('POST');
        $definition = $create ? 'required' : 'sometimes';
        $kind = $this->validationData()['kind'] ?? ($create ? Routine::KIND_AGENT : null);

        return [
            'name' => [$definition, 'required', 'string', 'max:255'],
            'description' => ['sometimes', 'nullable', 'string', 'max:10000'],
            'kind' => ['sometimes', Rule::in([Routine::KIND_AGENT, Routine::KIND_SCRIPT])],
            'agent_id' => [$definition, 'required', 'string', 'max:255'],
            'instructions' => [$kind === Routine::KIND_AGENT ? 'required' : 'sometimes', 'required', 'string', 'max:10000'],
            'script' => [$kind === Routine::KIND_SCRIPT ? 'required' : 'sometimes', 'required', 'string', 'max:524288'],
            'mode' => ['sometimes', Rule::in(Routine::MODES)],
            'notify' => ['sometimes', Rule::in(Routine::NOTIFIES)],
            'cron_expression' => [$definition, 'required', 'string', 'max:255', static function ($attribute, $value, $fail): void {
                if (is_string($value) && ! CronExpression::isValidExpression($value)) {
                    $fail('The cron expression is invalid.');
                }
            }],
            'timezone' => ['sometimes', 'required', 'string', 'timezone'],
            'keep_history' => ['sometimes', 'boolean:strict'],
            ...($create ? [] : ['is_active' => ['sometimes', 'boolean:strict']]),
        ];
    }

    /**
     * Translate the public field names into the shared domain input expected
     * by existing callers. Missing PATCH keys must stay missing.
     *
     * @return array<string, mixed>
     */
    public function definition(): array
    {
        $definition = $this->validated();
        foreach ([
            'agent_id' => 'agentId',
            'cron_expression' => 'cronExpression',
            'keep_history' => 'keepHistory',
            'is_active' => 'isActive',
        ] as $wire => $domain) {
            if (array_key_exists($wire, $definition)) {
                $definition[$domain] = $definition[$wire];
                unset($definition[$wire]);
            }
        }

        return $definition;
    }
}
