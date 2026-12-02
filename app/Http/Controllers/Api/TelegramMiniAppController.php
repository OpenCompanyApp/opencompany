<?php

namespace App\Http\Controllers\Api;

use App\Domain\Chat\Telegram\Application\TelegramMiniApp;
use App\Domain\Chat\Telegram\Application\TelegramMiniAppFailure;
use App\Http\Controllers\Controller;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Adapts the shared Mini App operations to the legacy API contract. */
class TelegramMiniAppController extends Controller
{
    public function __construct(private readonly TelegramMiniApp $miniApp) {}

    public function workspaces(Request $request): JsonResponse
    {
        return $this->legacyResponse(fn () => $this->miniApp->workspaces($request->validate([
            'init_data' => ['required', 'string'],
        ])));
    }

    public function session(Request $request): JsonResponse
    {
        return $this->legacyResponse(fn () => $this->miniApp->session($request->validate([
            'workspace_id' => ['required', 'string', 'exists:workspaces,id'],
            'init_data' => ['required', 'string'],
        ])));
    }

    public function panel(Request $request): JsonResponse
    {
        return $this->legacyResponse(fn () => $this->miniApp->panel($request->validate([
            'workspace_id' => ['required', 'string', 'exists:workspaces,id'],
            'init_data' => ['required', 'string'],
            'panel' => ['required', 'string', 'in:identity,settings,approvals,tasks,files,docs,routine,notifications'],
            'target_id' => ['nullable', 'string'],
        ])));
    }

    public function action(Request $request): JsonResponse
    {
        return $this->legacyResponse(fn () => $this->miniApp->action($request->validate([
            'workspace_id' => ['required', 'string', 'exists:workspaces,id'],
            'init_data' => ['required', 'string'],
            'action' => ['required', 'string', 'in:set_default_agent,set_conversation_mode,set_notification,set_digest,revoke_telegram_identity,repair_telegram_state,retry_telegram_delivery,replay_telegram_receipt,pause_task,resume_task,cancel_task,approve_approval,reject_approval,run_routine,pause_routine,resume_routine'],
            'conversation_id' => ['nullable', 'string'],
            'task_id' => ['nullable', 'string'],
            'approval_id' => ['nullable', 'string'],
            'routine_id' => ['nullable', 'string'],
            'delivery_id' => ['nullable', 'string'],
            'receipt_id' => ['nullable', 'string'],
            'identity_id' => ['nullable', 'string'],
            'repair_actions' => ['nullable', 'array'],
            'repair_actions.*' => ['string', 'in:expire_interactions,repair_conversations'],
            'agent_id' => ['nullable', 'string'],
            'mode' => ['nullable', 'string'],
            'observed_context_enabled' => ['nullable', 'boolean'],
            'event_type' => ['nullable', 'string'],
            'severity' => ['nullable', 'string'],
            'notification_mode' => ['nullable', 'string'],
            'schedule' => ['nullable', 'string'],
            'time' => ['nullable', 'string'],
            'enabled' => ['nullable', 'boolean'],
        ])));
    }

    /** Preserve the legacy error fields and check the feature switch before validation. */
    private function legacyResponse(callable $operation): JsonResponse
    {
        if (! config('telegram.mini_app_enabled', true)) {
            return response()->json(['ok' => false, 'error' => 'telegram_mini_app_disabled'], 404);
        }

        try {
            return response()->json(['ok' => true] + $operation());
        } catch (TelegramMiniAppFailure $failure) {
            return response()->json(['ok' => false] + $failure->details, $failure->status);
        }
    }
}
