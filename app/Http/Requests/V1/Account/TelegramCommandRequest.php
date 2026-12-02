<?php

namespace App\Http\Requests\V1\Account;

use Illuminate\Validation\Rule;

/** Validates only the parameters belonging to the requested Mini App command. */
class TelegramCommandRequest extends TelegramLaunchRequest
{
    private const TARGETS = [
        'set_default_agent' => 'conversation_id',
        'set_conversation_mode' => 'conversation_id',
        'set_notification' => 'conversation_id',
        'set_digest' => 'conversation_id',
        'revoke_telegram_identity' => 'identity_id',
        'retry_telegram_delivery' => 'delivery_id',
        'replay_telegram_receipt' => 'receipt_id',
        'pause_task' => 'task_id',
        'resume_task' => 'task_id',
        'cancel_task' => 'task_id',
        'approve_approval' => 'approval_id',
        'reject_approval' => 'approval_id',
        'run_routine' => 'routine_id',
        'pause_routine' => 'routine_id',
        'resume_routine' => 'routine_id',
    ];

    public function rules(): array
    {
        $command = $this->validationData()['command'] ?? null;
        $rules = parent::rules() + ['command' => ['required', Rule::in([...array_keys(self::TARGETS), 'repair_telegram_state'])]];
        $id = ['string', 'max:255', 'not_regex:/\x00/'];
        if (is_string($command) && isset(self::TARGETS[$command])) {
            $rules['target_id'] = [$command === 'set_default_agent' ? 'sometimes' : 'required', 'filled', ...$id];
        }

        return $rules + match ($command) {
            'set_default_agent' => ['agent_id' => ['present', 'nullable', ...$id]],
            'set_conversation_mode' => [
                'mode' => ['required', Rule::in(['command_center', 'free_response', 'observed', 'ignored'])],
                'observed_context_enabled' => ['sometimes', 'boolean:strict'],
            ],
            'set_notification' => [
                'event_type' => ['required', 'string', 'max:100'],
                'severity' => ['required', 'string', 'max:50'],
                'notification_mode' => ['required', Rule::in(['immediate', 'silent', 'digest', 'digest_only', 'batched', 'off'])],
                'enabled' => ['sometimes', 'boolean:strict'],
            ],
            'set_digest' => [
                'schedule' => ['required', Rule::in(['daily', 'weekly', 'off'])],
                'time' => ['sometimes', 'date_format:H:i'],
                'enabled' => ['sometimes', 'boolean:strict'],
            ],
            'repair_telegram_state' => [
                'repair_actions' => ['required', 'array', 'min:1', 'max:2'],
                'repair_actions.*' => ['required', 'distinct', Rule::in(['expire_interactions', 'repair_conversations'])],
            ],
            default => [],
        };
    }

    /**
     * Translate the uniform v1 target to the domain operation's typed input.
     *
     * @return array<string, mixed>
     */
    public function commandData(string $workspace): array
    {
        $data = $this->safe()->except(['command', 'target_id']);
        $action = $this->validated('command');

        if (isset(self::TARGETS[$action]) && $this->validated('target_id') !== null) {
            $data[self::TARGETS[$action]] = $this->validated('target_id');
        }
        if (($data['notification_mode'] ?? null) === 'digest_only') {
            $data['notification_mode'] = 'digest-only';
        }

        return $data + ['workspace_id' => $workspace, 'action' => $action];
    }
}
