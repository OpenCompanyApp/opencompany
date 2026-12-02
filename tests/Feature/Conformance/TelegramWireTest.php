<?php

namespace Tests\Feature\Conformance;

use App\Domain\Chat\Telegram\Application\TelegramApprovalRenderer;
use App\Domain\Chat\Telegram\Application\TelegramCardRenderer;
use App\Domain\Chat\Telegram\Application\TelegramMediaItemExtractor;
use App\Domain\Chat\Telegram\Application\TelegramMessageTextRenderer;
use App\Domain\Chat\Telegram\Application\TelegramMiniAppVerifier;
use App\Domain\Chat\Telegram\Application\TelegramRateLimitException;
use App\Domain\Chat\Telegram\Application\TelegramWebhookPipeline;
use App\Models\ApprovalRequest;
use App\Models\User;
use App\Models\Workspace;
use App\Services\TelegramService;
use Carbon\Carbon;
use Illuminate\Support\Facades\Http;
use ReflectionClass;
use Tests\TestCase;

/** Records PHP's wire behavior without entering workspace routing or writing receipts. */
class TelegramWireTest extends TestCase
{
    private const TOKEN = '123:fixture-token';

    public function test_telegram_wire_contract(): void
    {
        $now = 1780000000;
        $this->travelTo(Carbon::createFromTimestamp($now));
        $this->record('inbound', $this->inbound($now));
        $this->record('outbound', $this->outbound());
        $this->record('mini-app', $this->miniApp($now));
    }

    /** Exercise PHP's existing classifier, prompt renderer and media extractor directly. */
    private function inbound(int $now): array
    {
        $pipeline = new ReflectionClass(TelegramWebhookPipeline::class);
        $instance = $pipeline->newInstanceWithoutConstructor();
        $text = new TelegramMessageTextRenderer;
        $media = new TelegramMediaItemExtractor;
        $from = ['id' => 3750000001, 'is_bot' => false, 'first_name' => 'Fixture'];
        $chat = ['id' => -1006123000042, 'type' => 'supergroup', 'title' => 'Fixture group'];
        $msg = ['message_id' => 31, 'date' => $now, 'chat' => $chat, 'from' => $from, 'message_thread_id' => 4, 'is_topic_message' => true];
        $updates = [
            ['message' => $msg + ['text' => '/topic@ExampleBot agent Iris', 'entities' => [['type' => 'bot_command', 'offset' => 0, 'length' => 17]]]],
            ['edited_message' => $msg + ['text' => "  a corrected message  ", 'effect_id' => '502']],
            ['message' => $msg + ['media_group_id' => 'album-1', 'caption' => 'Attached & ready', 'photo' => [
                ['file_id' => 'large', 'file_unique_id' => 'unique-large', 'file_size' => 1200, 'width' => 500, 'height' => 500],
                ['file_id' => 'small', 'file_unique_id' => 'unique-small', 'file_size' => 12, 'width' => 50, 'height' => 50],
            ]]],
            ['message' => $msg + ['document' => ['file_id' => 'doc', 'file_unique_id' => 'unique-doc', 'file_name' => 'Report <Q4>.pdf']]],
            ['message' => $msg + ['paid_media' => ['star_count' => 5, 'paid_media' => [
                ['type' => 'preview', 'width' => 250],
                ['type' => 'video', 'video' => ['file_id' => 'paid-video', 'file_unique_id' => 'unique-paid-video']],
            ]]]],
            ['message' => $msg + ['venue' => ['title' => 'HQ', 'location' => ['latitude' => 50.85, 'longitude' => 4.35]]]],
            ['message' => $msg + ['forum_topic_created' => ['name' => 'Planning', 'icon_color' => 0x6FB9F0]]],
            ['callback_query' => ['id' => 'callback-1', 'from' => $from, 'message' => $msg + ['text' => 'Choose'], 'data' => 'approve:fixture', 'chat_instance' => 'ci-1']],
            ['callback_query' => ['id' => 'callback-2', 'from' => $from, 'inline_message_id' => 'inline-1', 'data' => 'inspect:fixture', 'chat_instance' => 'ci-1']],
            ['message_reaction' => ['chat' => $chat, 'message_id' => 31, 'user' => $from, 'date' => $now, 'old_reaction' => [], 'new_reaction' => [['type' => 'emoji', 'emoji' => '👍']]]],
            ['message_reaction_count' => ['chat' => $chat, 'message_id' => 31, 'date' => $now, 'reactions' => [['type' => ['type' => 'emoji', 'emoji' => '👍'], 'total_count' => 4]]]],
            ['my_chat_member' => ['chat' => $chat, 'from' => $from, 'date' => $now, 'old_chat_member' => ['status' => 'left', 'user' => $from], 'new_chat_member' => ['status' => 'member', 'user' => $from]]],
            ['chat_member' => ['chat' => $chat, 'from' => $from, 'date' => $now, 'old_chat_member' => ['status' => 'member', 'user' => $from], 'new_chat_member' => ['status' => 'left', 'user' => $from]]],
            ['deleted_business_messages' => ['business_connection_id' => 'business-1', 'chat' => $chat, 'message_ids' => [31, 32]]],
            ['inline_query' => ['id' => 'query-1', 'from' => $from, 'query' => 'launch', 'offset' => '']],
            ['guest_message' => $msg + ['guest_query_id' => 'guest-1', 'text' => 'Hello']],
            ['poll_answer' => ['poll_id' => 'poll-1', 'user' => $from, 'option_ids' => [1]]],
            ['future_update' => ['x' => 1]],
        ];

        return array_map(function (array $update, int $index) use ($pipeline, $instance, $text, $media): array {
            $update = ['update_id' => 99000 + $index] + $update;
            $kind = $pipeline->getMethod('detectUpdateType')->invoke($instance, $update);
            $result = ['update_kind' => $kind];
            if (in_array($kind, ['message', 'edited_message', 'guest_message'], true)) {
                $message = $update[$kind];
                $result += [
                    'text' => $text->messageText($message),
                    'is_command' => $kind === 'message' && $pipeline->getMethod('isBotCommand')->invoke($instance, $message),
                    'media' => $media->telegramMediaItems($message),
                ];
            }

            return ['update' => $update, 'php' => $result];
        }, $updates, array_keys($updates));
    }

    /** Capture actual JSON calls and the PHP queue backoff signal using a fake Bot API. */
    private function outbound(): array
    {
        config(['telegram.bot_api_base_url' => 'https://telegram-fixture.test']);
        Http::preventStrayRequests();
        Http::fake([
            '*/answerCallbackQuery' => Http::response(['ok' => false, 'description' => 'Too Many Requests', 'error_code' => 429, 'parameters' => ['retry_after' => 17]], 429),
            '*' => Http::response(['ok' => true, 'result' => ['message_id' => 31]]),
        ]);
        $class = new ReflectionClass(TelegramService::class);
        $api = $class->newInstanceWithoutConstructor();
        $class->getProperty('botToken')->setValue($api, self::TOKEN);
        $chat = '-1006123000042';
        $cardText = "Table row draft\n\nTable: Research & <Ops>\nOwner: O'Reilly\n\n- Review the draft\nConfirm before OpenCompany creates this row.";
        $markdown = "# Results\n\n**Check** & <raw>\n- a `code<>` line\n> quoted\n\n[View](https://example.test/?a=1&b=2)";
        $card = new TelegramCardRenderer;
        $approval = new ApprovalRequest([
            'title' => 'Send <status> update',
            'type' => 'access',
            'description' => 'Share the approved incident summary.',
            'tool_execution_context' => ['tool_slug' => 'send_status', 'parameters' => ['api_key' => 'fixture-value', 'channel' => 'ops']],
        ]);
        $approval->setRelation('requester', new User(['name' => 'Iris & Forge']));
        $workspace = new Workspace(['name' => 'R&D']);
        $keyboard = $card->inlineKeyboard([[['text' => 'Approve once', 'callback_data' => 'approve:fixture'], ['text' => 'Reject', 'callback_data' => 'reject:fixture']]]);

        $api->sendMessage($chat, $card->cardHtml($cardText), replyToMessageId: 31, messageThreadId: 4, disableNotification: true);
        $api->sendMessage($chat, (new TelegramApprovalRenderer)->pendingHtml($approval, $workspace), $keyboard);
        $api->editMessageText($chat, 31, TelegramService::markdownToTelegramHtml($markdown));
        $api->deleteMessage($chat, 31);
        $api->sendChatAction($chat, messageThreadId: 4);
        $api->sendMessageDraft('3750000001', 17, '<b>Working</b>', 4);

        try {
            $api->answerCallbackQuery('callback-1');
            $this->fail('Expected queue backoff');
        } catch (TelegramRateLimitException $error) {
            $retry = $error->retryAfter;
        }

        return [
            'legacy_card' => $cardText,
            'markdown' => $markdown,
            'calls' => Http::recorded()->map(fn (array $pair): array => [
                'method' => basename(parse_url($pair[0]->url(), PHP_URL_PATH)),
                'payload' => $pair[0]->data(),
            ])->all(),
            'retry_after' => $retry,
        ];
    }

    /** Sign with a synthetic bot token and run PHP's actual Mini App verifier at a fixed clock. */
    private function miniApp(int $now): array
    {
        $params = ['auth_date' => (string) $now, 'query_id' => 'fixture + query', 'user' => '{"id":3750000001,"first_name":"Iris & Forge"}'];
        $check = implode("\n", array_map(fn ($key) => "{$key}={$params[$key]}", array_keys($params)));
        $hash = hash_hmac('sha256', $check, hash_hmac('sha256', self::TOKEN, 'WebAppData', true));
        $input = http_build_query($params + ['hash' => $hash]);
        $verifier = new TelegramMiniAppVerifier;

        return ['input' => $input, 'now' => $now, 'token' => self::TOKEN, 'verified' => $verifier->verify($input, self::TOKEN)];
    }

    /** Regenerate only by explicit opt-in. The normal CI path verifies the checked-in snapshots. */
    private function record(string $name, array $fixture): void
    {
        $path = base_path("tests/conformance/telegram/{$name}.json");
        $json = json_encode($fixture, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR)."\n";
        if (getenv('RECORD_TELEGRAM_CONFORMANCE') === '1') {
            file_put_contents($path, $json);
        }
        $this->assertSame($json, file_get_contents($path), "Fixture {$name} differs from PHP");
    }
}
