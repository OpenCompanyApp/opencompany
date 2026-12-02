<?php

namespace App\Domain\Chat\Telegram\Application;

use App\Models\IntegrationSetting;
use App\Models\TelegramConversation;
use App\Models\TelegramDelivery;
use App\Models\User;
use App\Models\UserExternalIdentity;
use App\Services\TelegramService;
use Illuminate\Support\Str;

/**
 * Owns workspace Telegram administrator operations shared by both API contracts.
 * Test sends are limited to the actor's verified link or an observed private chat.
 */
class TelegramAdministration
{
    /** Resolve the active bot in the authorized workspace. */
    public function setting(): IntegrationSetting
    {
        return IntegrationSetting::forWorkspace()->where('integration_id', 'telegram')
            ->where('enabled', true)->firstOrFail();
    }

    /**
     * Record the outgoing diagnostic message even if Telegram rejects it.
     *
     * @return array{target: string, delivery: TelegramDelivery, error: ?string}|null
     */
    public function sendTest(User $actor, IntegrationSetting $setting): ?array
    {
        $target = $this->testTarget($actor, $setting);
        if ($target === null) {
            return null;
        }

        $text = 'OpenCompany Telegram test '.now()->format('Y-m-d H:i:s T');
        $delivery = TelegramDelivery::create([
            'id' => Str::uuid()->toString(),
            'workspace_id' => $setting->workspace_id,
            'integration_setting_id' => $setting->id,
            'chat_id' => $target['chat_id'],
            'topic_id' => $target['topic_id'],
            'direct_messages_topic_id' => $target['direct_messages_topic_id'],
            'parse_mode' => 'HTML',
            'renderer_version' => 'telegram-admin-test-send:v1',
            'status' => 'pending',
            'request_payload' => [
                'method' => 'sendMessage',
                'text' => $text,
                'target' => $target['kind'],
            ],
        ]);

        try {
            $result = app(TelegramService::class)->sendMessage(
                $target['chat_id'],
                htmlspecialchars($text, ENT_QUOTES, 'UTF-8'),
                messageThreadId: TelegramService::messageThreadIdForTopic($target['topic_id']),
                directMessagesTopicId: TelegramService::directMessagesTopicId($target['direct_messages_topic_id']),
            );

            $delivery->update([
                'status' => 'sent',
                'telegram_message_id' => isset($result['message_id']) ? (string) $result['message_id'] : null,
                'response_payload' => $result,
                'attempts' => 1,
                'sent_at' => now(),
            ]);
        } catch (\Throwable $e) {
            $delivery->update([
                'status' => 'failed',
                'provider_error_code' => $e::class,
                'provider_error_message' => Str::limit($e->getMessage(), 2000),
                'attempts' => 1,
            ]);

            return ['target' => $target['label'], 'delivery' => $delivery->fresh(), 'error' => Str::limit($e->getMessage(), 300)];
        }

        return ['target' => $target['label'], 'delivery' => $delivery->fresh(), 'error' => null];
    }

    /**
     * @return array{kind: string, label: string, chat_id: string, topic_id: ?string, direct_messages_topic_id: ?string}|null
     */
    private function testTarget(User $user, IntegrationSetting $setting): ?array
    {
        $identity = UserExternalIdentity::query()
            ->where('provider', 'telegram')
            ->where('user_id', $user->id)
            ->first();

        if ($identity) {
            $conversation = TelegramConversation::where('workspace_id', $setting->workspace_id)
                ->where('integration_setting_id', $setting->id)
                ->where('chat_type', 'private')
                ->where('chat_id', $identity->external_id)
                ->first();

            return [
                'kind' => 'linked_identity',
                'label' => $identity->display_name ?: 'linked Telegram identity',
                'chat_id' => $identity->external_id,
                'topic_id' => $conversation?->topic_id,
                'direct_messages_topic_id' => $conversation?->direct_messages_topic_id,
            ];
        }

        $conversation = TelegramConversation::where('workspace_id', $setting->workspace_id)
            ->where('integration_setting_id', $setting->id)
            ->where('chat_type', 'private')
            ->latest('last_seen_at')
            ->latest()
            ->first();

        if (! $conversation) {
            return null;
        }

        return [
            'kind' => 'recent_private_conversation',
            'label' => $conversation->title ?: 'recent private conversation',
            'chat_id' => $conversation->chat_id,
            'topic_id' => $conversation->topic_id,
            'direct_messages_topic_id' => $conversation->direct_messages_topic_id,
        ];
    }
}
