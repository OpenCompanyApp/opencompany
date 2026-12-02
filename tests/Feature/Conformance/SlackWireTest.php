<?php

namespace Tests\Feature\Conformance {

    use Illuminate\Http\Client\Request as RecordedRequest;
    use Illuminate\Http\Request;
    use Illuminate\Support\Facades\Http;
    use OpenCompany\Chatogrator\Adapters\Slack\SlackAdapter;
    use OpenCompany\Chatogrator\Adapters\Slack\SlackCardRenderer;
    use OpenCompany\Chatogrator\Adapters\Slack\SlackCrypto;
    use OpenCompany\Chatogrator\Adapters\Slack\SlackFormatConverter;
    use OpenCompany\Chatogrator\Cards\Card;
    use OpenCompany\Chatogrator\Cards\Elements\Text;
    use OpenCompany\Chatogrator\Cards\Interactive\Button;
    use OpenCompany\Chatogrator\Cards\Interactive\LinkButton;
    use OpenCompany\Chatogrator\Chat;
    use OpenCompany\Chatogrator\Errors\ChatError;
    use OpenCompany\Chatogrator\Messages\FileUpload;
    use OpenCompany\Chatogrator\Messages\PostableMessage;
    use PHPUnit\Framework\Attributes\PreserveGlobalState;
    use PHPUnit\Framework\Attributes\RunInSeparateProcess;
    use Tests\TestCase;

    /**
     * Records the Slack wire behavior of the locked Chatogrator v1.2.0 adapter
     * without entering workspace routing, queueing or receipt writes.
     *
     * Payloads follow Slack's API documentation. `php` is what the PHP code does
     * exactly. Where that encodes a defect, `expected_fix` carries a one-line
     * reason and the output the Rust adapter must produce instead.
     */
    class SlackWireTest extends TestCase
    {
        private const SIGNING_SECRET = '8f742231b10e8888abcd99fixture';

        private const BOT_TOKEN = 'xoxb-1234-56789abcdefghijklmnop';

        private const BOT_USER_ID = 'U0LAN0Z89';

        public const NOW = 1780000000;

        private const CHANNEL = 'C2147483705';

        private const TS = '1503435956.000247';

        #[RunInSeparateProcess]
        #[PreserveGlobalState(false)]
        public function test_slack_wire_contract(): void
        {
            \OpenCompany\Chatogrator\Adapters\Slack\freezeWireClock();
            $this->record('inbound', $this->inbound());
            $this->record('render', $this->render());
            $this->record('outbound', $this->outbound());
        }

        /** Sign and dispatch realistic Events API envelopes and interactivity forms. */
        private function inbound(): array
        {
            $event = fn (string $type, array $event, string $eventId = 'Ev123ABC456'): string => (json_encode([
                'token' => 'XXYYZZ', 'team_id' => 'T123ABC456', 'api_app_id' => 'A123ABC456',
                'event' => ['type' => $type, ...$event],
                'type' => 'event_callback',
                'authorizations' => [['team_id' => 'T123ABC456', 'user_id' => 'U123ABC456', 'is_bot' => false, 'is_enterprise_install' => false]],
                'event_id' => $eventId, 'event_context' => '4LhyNB8Fcp8NZjRYOiL7Bg', 'event_time' => 1234567890,
            ], JSON_UNESCAPED_SLASHES));
            $form = fn (array $fields): string => http_build_query($fields);
            $file = [
                'id' => 'F0RDC39U1', 'created' => 1529342081, 'timestamp' => 1529342081,
                'name' => 'ghostrap.png', 'title' => 'ghostrap.png', 'mimetype' => 'image/png', 'filetype' => 'png', 'pretty_type' => 'PNG',
                'user' => 'U123ABC456', 'editable' => false, 'size' => 196920, 'mode' => 'hosted', 'is_external' => false,
                'url_private' => 'https://files.slack.com/files-pri/T123ABC456-F0RDC39U1/ghostrap.png',
                'url_private_download' => 'https://files.slack.com/files-pri/T123ABC456-F0RDC39U1/download/ghostrap.png',
                'original_w' => 512, 'original_h' => 512,
            ];
            $blockActions = [
                'type' => 'block_actions',
                'team' => ['id' => 'T9TK3CUKW', 'domain' => 'example'],
                'user' => ['id' => 'UA8RXUSPL', 'username' => 'jtorrance', 'team_id' => 'T9TK3CUKW'],
                'api_app_id' => 'AABA1ABCD', 'token' => '9s8d9as89d8as9d8as989',
                'container' => ['type' => 'message', 'message_ts' => '1548261231.000200', 'channel_id' => 'CBR2V3XEX', 'is_ephemeral' => false],
                'trigger_id' => '12321423423.333649436676.d8c1bb837935619ccad0f624c448ffb3',
                'channel' => ['id' => 'CBR2V3XEX', 'name' => 'review-updates'],
                'message' => ['type' => 'message', 'text' => 'This content can\'t be displayed.', 'user' => 'U0LAN0Z89', 'ts' => '1548261231.000200', 'thread_ts' => '1548261200.000100'],
                'response_url' => 'https://hooks.slack.com/actions/AABA1ABCD/1232321423432/D09sSasdasdAS9091209',
                'actions' => [[
                    'action_id' => 'WaXA', 'block_id' => '=qXel',
                    'text' => ['type' => 'plain_text', 'text' => 'View', 'emoji' => true],
                    'value' => 'click_me_123', 'type' => 'button', 'action_ts' => '1548426417.840180',
                ]],
            ];
            $viewSubmission = [
                'type' => 'view_submission', 'team' => ['id' => 'T1234567', 'domain' => 'example-domain'],
                'user' => ['id' => 'U1234567', 'username' => 'example-user'],
                'view' => [
                    'id' => 'VNHU13V36', 'type' => 'modal', 'team_id' => 'T1234567', 'private_metadata' => 'shhh-its-secret', 'callback_id' => 'modal-with-inputs',
                    'title' => ['type' => 'plain_text', 'text' => 'Modal Title'],
                    'state' => ['values' => ['multiline' => ['mlvalue' => ['type' => 'plain_text_input', 'value' => 'This is my example inputted value']]]],
                    'hash' => '156663117.cd33ad1f',
                ],
                'api_app_id' => 'A1234567',
                'trigger_id' => '24571818370.22717085937.b9c7ca14b87be6b44ff5864edba8306f',
            ];
            $viewClosed = [
                'type' => 'view_closed', 'team' => ['id' => 'TXXXXXX', 'domain' => 'coverbands'],
                'user' => ['id' => 'UXXXXXX', 'name' => 'dreamweaver'],
                'view' => ['id' => 'VXXXXXX', 'type' => 'modal', 'title' => ['type' => 'plain_text', 'text' => 'Modal Title'], 'blocks' => [], 'callback_id' => 'modal-with-inputs'],
                'api_app_id' => 'AXXXXXX', 'is_cleared' => false,
            ];
            $slash = $form([
                'token' => 'gIkuvaNzQIHg97ATvDxqgjtO', 'team_id' => 'T0001', 'team_domain' => 'example',
                'channel_id' => self::CHANNEL, 'channel_name' => 'test', 'user_id' => 'U2147483697', 'user_name' => 'Steve',
                'command' => '/weather', 'text' => '94070', 'response_url' => 'https://hooks.slack.com/commands/1234/5678',
                'trigger_id' => '13345224609.738474920.8088930838d88f008e0', 'api_app_id' => 'A123456',
            ]);
            // name => [content type, raw body, signature override, timestamp offset]
            $cases = [
                'url_verification' => ['application/json', '{"type":"url_verification","challenge":"3eZbrw1aBBr2adZoND1KcCT9kah9qx3N","token":"XXYYZZ"}'],
                'message_in_channel' => ['application/json', $event('message', ['channel' => 'C123ABC456', 'user' => 'U123ABC456', 'text' => 'Hello world', 'ts' => '1355517523.000005', 'channel_type' => 'channel'])],
                'message_with_formatting' => ['application/json', $event('message', ['channel' => 'C123ABC456', 'user' => 'U123ABC456', 'text' => 'Hey <@U012AB3CD>, check *this* out and <https://example.com/docs|the docs>', 'ts' => '1355517524.000005', 'channel_type' => 'channel'])],
                'app_mention' => ['application/json', $event('app_mention', ['user' => 'U061F7AUR', 'text' => '<@U0LAN0Z89> is it everything a river should be?', 'ts' => '1515449522.000016', 'channel' => 'C123ABC456', 'event_ts' => '1515449522000016'], 'Ev061F7AUR')],
                'direct_message' => ['application/json', $event('message', ['channel' => 'D0L4B9P0Q', 'channel_type' => 'im', 'user' => 'U123ABC456', 'text' => 'Investigate revenue churn', 'ts' => '1529342089.000087'])],
                'thread_reply' => ['application/json', $event('message', ['channel' => 'C123ABC456', 'user' => 'U123ABC456', 'text' => 'Also check the audit log', 'ts' => '1673464745.620769', 'thread_ts' => '1673464730.703009', 'channel_type' => 'channel'])],
                'message_changed' => ['application/json', $event('message', ['subtype' => 'message_changed', 'hidden' => true, 'channel' => 'C123ABC456', 'ts' => '1358878755.000001', 'message' => ['type' => 'message', 'user' => 'U123ABC456', 'text' => 'Hello, world!', 'ts' => '1355517523.000005', 'edited' => ['user' => 'U123ABC456', 'ts' => '1358878755.000001']]])],
                'message_deleted' => ['application/json', $event('message', ['subtype' => 'message_deleted', 'hidden' => true, 'channel' => 'C123ABC456', 'ts' => '1358878755.000001', 'deleted_ts' => '1358878749.000002'])],
                'message_with_files' => ['application/json', $event('message', ['text' => 'We got one!', 'files' => [$file], 'user' => 'U123ABC456', 'upload' => true, 'display_as_bot' => false, 'bot_id' => null, 'ts' => '1529342088.000086', 'channel' => 'D0L4B9P0Q', 'event_ts' => '1529342088.000086', 'channel_type' => 'im'])],
                'bot_message' => ['application/json', $event('message', ['subtype' => 'bot_message', 'ts' => '1358877455.000010', 'text' => 'Pushing is the answer', 'bot_id' => 'BB12033', 'username' => 'github', 'icons' => new \stdClass, 'channel' => 'C123ABC456'])],
                'own_bot_echo' => ['application/json', $event('message', ['subtype' => 'bot_message', 'ts' => '1358877456.000010', 'text' => 'Working on it', 'bot_id' => 'B0LAN0Z89', 'app_id' => 'A123ABC456', 'channel' => 'C123ABC456'])],
                'reaction_added' => ['application/json', $event('reaction_added', ['user' => 'U123ABC456', 'reaction' => 'thumbsup', 'item_user' => 'U222222222', 'item' => ['type' => 'message', 'channel' => 'C123ABC456', 'ts' => '1360782400.498405', 'channel_type' => 'channel'], 'event_ts' => '1360782804.083113'])],
                'reaction_removed' => ['application/json', $event('reaction_removed', ['user' => 'U123ABC456', 'reaction' => 'thumbsup', 'item_user' => 'U222222222', 'item' => ['type' => 'message', 'channel' => 'C123ABC456', 'ts' => '1360782400.498405'], 'event_ts' => '1360782805.083113'])],
                'member_joined_channel' => ['application/json', $event('member_joined_channel', ['user' => 'W123ABC456', 'channel' => 'C123ABC456', 'channel_type' => 'C', 'team' => 'T123ABC456', 'inviter' => 'U123456789', 'enterprise' => 'E123456789'])],
                'member_left_channel' => ['application/json', $event('member_left_channel', ['user' => 'W123ABC456', 'channel' => 'C123ABC456', 'channel_type' => 'C', 'team' => 'T123ABC456'])],
                'channel_join_subtype' => ['application/json', $event('message', ['subtype' => 'channel_join', 'ts' => '1358877458.000011', 'user' => 'U2147483828', 'text' => '<@U2147483828|cal> has joined the channel', 'inviter' => 'U123456789', 'channel' => 'C123ABC456'])],
                'channel_name_subtype' => ['application/json', $event('message', ['subtype' => 'channel_name', 'ts' => '1403051575.000408', 'user' => 'U123ABC456', 'text' => '<@U123ABC456|bobby> set the channel name to: planning', 'name' => 'planning', 'channel' => 'C123ABC456'])],
                'pinned_item_subtype' => ['application/json', $event('message', ['subtype' => 'pinned_item', 'ts' => '1403051575.000409', 'user' => 'U123ABC456', 'text' => '<@U123ABC456|bobby> pinned a message to this channel', 'channel' => 'C123ABC456', 'attachments' => [['id' => 1, 'channel' => 'C123ABC456', 'message' => ['text' => 'hello']]]])],
                'block_actions' => ['application/x-www-form-urlencoded', $form(['payload' => json_encode($blockActions, JSON_UNESCAPED_SLASHES)])],
                'view_submission' => ['application/x-www-form-urlencoded', $form(['payload' => json_encode($viewSubmission, JSON_UNESCAPED_SLASHES)])],
                'view_closed' => ['application/x-www-form-urlencoded', $form(['payload' => json_encode($viewClosed, JSON_UNESCAPED_SLASHES)])],
                'slash_command' => ['application/x-www-form-urlencoded', $slash],
                'ssl_check' => ['application/x-www-form-urlencoded', $form(['ssl_check' => '1', 'token' => 'XXYYZZ'])],
                'app_rate_limited' => ['application/json', json_encode(['token' => 'Jhj5dZrVaK7ZwHHjRyZWjbDl', 'type' => 'app_rate_limited', 'team_id' => 'T123ABC456', 'minute_rate_limited' => 1518467820, 'api_app_id' => 'A123ABC456'])],
                'unknown_envelope' => ['application/json', $event('future_event', ['x' => 1])],
                'invalid_json' => ['application/json', '{"type":"event_callback","event":'],
                'invalid_form_payload' => ['application/x-www-form-urlencoded', $form(['payload' => '{not json'])],
                'form_without_payload' => ['application/x-www-form-urlencoded', $form(['foo' => 'bar'])],
                'missing_signature' => ['application/json', $event('message', ['channel' => 'C123ABC456', 'user' => 'U123ABC456', 'text' => 'unsigned', 'ts' => '1355517523.000005']), 'none'],
                'wrong_signature' => ['application/json', $event('message', ['channel' => 'C123ABC456', 'user' => 'U123ABC456', 'text' => 'forged', 'ts' => '1355517523.000005']), 'v0='.str_repeat('0', 64)],
                'stale_timestamp' => ['application/json', $event('message', ['channel' => 'C123ABC456', 'user' => 'U123ABC456', 'text' => 'replayed', 'ts' => '1355517523.000005']), null, -301],
                'future_timestamp' => ['application/json', $event('message', ['channel' => 'C123ABC456', 'user' => 'U123ABC456', 'text' => 'clock skew', 'ts' => '1355517523.000005']), null, 301],
            ];
            $parsed = ['message_in_channel', 'message_with_formatting', 'direct_message', 'bot_message', 'own_bot_echo'];
            // name => why the recorded dispatch is a defect. The fixed output keeps PHP's
            // response but delivers nothing as conversation content.
            $fixed = [
                'own_bot_echo' => "Chatogrator compares a bot message's bot_id with the bot user id, so the app's own echo is never recognised as self and is dispatched again.",
                'channel_join_subtype' => 'A join record is delivered as if the member had typed it.',
                'channel_name_subtype' => 'A channel rename record is delivered as if the member had typed it.',
                'pinned_item_subtype' => 'A pin record is delivered as if the member had typed it.',
            ];

            return [
                'now' => self::NOW,
                'secret' => self::SIGNING_SECRET,
                'bot_user_id' => self::BOT_USER_ID,
                'cases' => array_map(fn (string $name, array $case): array => $this->inboundCase($name, $case, $parsed, $fixed), array_keys($cases), $cases),
            ];
        }

        /** Sign one request like Slack does and run it through Chatogrator's webhook entrypoint. */
        private function inboundCase(string $name, array $case, array $parsed, array $fixed): array
        {
            [$contentType, $body, $signature, $offset] = array_pad($case, 4, null);
            $timestamp = (string) (self::NOW + ($offset ?? 0));
            $signed = $signature !== 'none';
            $signature ??= $this->signature($body, (int) $timestamp);
            $headers = array_filter([
                'Content-Type' => $contentType,
                'X-Slack-Signature' => $signed ? $signature : null,
                'X-Slack-Request-Timestamp' => $signed ? $timestamp : null,
            ], fn ($value) => $value !== null);
            $request = Request::create('/api/webhooks/chat/slack', 'POST', [], [], [], [], $body);
            foreach ($headers as $header => $value) {
                $request->headers->set($header, $value);
            }
            $log = [];
            $response = $this->recordingChat($log)->handleWebhook('slack', $request);
            $php = ['status' => $response->getStatusCode(), 'content' => $response->getContent(), 'content_type' => $response->headers->get('Content-Type'), 'handlers' => $log];
            if (in_array($name, $parsed, true)) {
                $php['parsed'] = $this->adapter()->parseMessage(json_decode($body, true)['event'])->toJSON();
            }
            $result = [
                'name' => $name,
                'request' => ['headers' => $headers, 'body' => $body],
                'signature_valid' => $signed && SlackCrypto::verifySignature($body, $signature, $timestamp, self::SIGNING_SECRET),
                'php' => $php,
            ];
            if ($name === 'ssl_check') {
                $result['expected_fix'] = ['reason' => 'A signed Slack SSL check expects a successful acknowledgement.', 'output' => ['status' => 200, 'content' => '', 'content_type' => null, 'handlers' => []]];
            } elseif (isset($fixed[$name])) {
                $result['expected_fix'] = ['reason' => $fixed[$name], 'output' => ['status' => $php['status'], 'content' => $php['content'], 'content_type' => $php['content_type'], 'handlers' => []]];
            }

            return $result;
        }

        /** A fresh synchronous runtime whose handlers append what they received. */
        private function recordingChat(array &$log): Chat
        {
            $chat = Chat::make('slack-fixture')->adapter('slack', $this->adapter());
            $chat->onNewMention(function ($thread, $message) use (&$log): void {
                $log[] = ['handler' => 'mention', 'threadId' => $thread->id, 'message' => $message->toJSON()];
            });
            // Pattern handlers run for every dispatched message, mentioned or not.
            $chat->onNewMessage('/.*/', function ($thread, $message) use (&$log): void {
                $log[] = ['handler' => 'pattern', 'threadId' => $thread->id, 'message' => $message->toJSON()];
            });
            $chat->onAction(function ($event) use (&$log): void {
                $log[] = ['handler' => 'action', 'actionId' => $event->actionId, 'value' => $event->value, 'triggerId' => $event->triggerId, 'threadId' => $event->threadId, 'user' => $event->user->toJSON()];
            });
            $chat->onSlashCommand(function ($event) use (&$log): void {
                $log[] = ['handler' => 'slash_command', 'command' => $event->command, 'text' => $event->text, 'userId' => $event->userId, 'triggerId' => $event->triggerId];
            });
            $chat->onReactionAdded(function ($event) use (&$log): void {
                $log[] = ['handler' => 'reaction_added', 'emoji' => $event->emoji, 'messageId' => $event->messageId, 'user' => $event->user->toJSON(), 'threadId' => $event->thread->id];
            });
            $chat->onReactionRemoved(function ($event) use (&$log): void {
                $log[] = ['handler' => 'reaction_removed', 'emoji' => $event->emoji, 'messageId' => $event->messageId, 'user' => $event->user->toJSON(), 'threadId' => $event->thread->id];
            });
            $chat->onMessageEdited(function ($event) use (&$log): void {
                $log[] = ['handler' => 'message_edited', 'threadId' => $event->threadId, 'message' => $event->message, 'previousMessage' => $event->previousMessage];
            });
            $chat->onMessageDeleted(function ($event) use (&$log): void {
                $log[] = ['handler' => 'message_deleted', 'threadId' => $event->threadId, 'deletedTs' => $event->deletedTs];
            });
            $chat->onModalSubmit(function ($event) use (&$log): mixed {
                $log[] = ['handler' => 'modal_submit', 'callbackId' => $event->callbackId, 'values' => $event->values];

                return null;
            });
            $chat->onModalClose(function ($event) use (&$log): void {
                $log[] = ['handler' => 'modal_close', 'callbackId' => $event->callbackId];
            });

            return $chat;
        }

        /** Exercise both directions of Chatogrator's format converter and its Block Kit card renderer. */
        private function render(): array
        {
            $converter = new SlackFormatConverter;
            $slackTexts = [
                'Hello world',
                'Hey <@U012AB3CD>, check *this* out and <https://example.com/docs|the docs>',
                'R&amp;D &lt; 5 &amp;&amp; &quot;x&quot; &gt; 3',
                '<!here>: deploy at <!date^1392734382^{date_num} at {time}|February 18th, 2014 at 4:39 PM PST>',
                'Ticket <https://example.test/issues/42?a=1&amp;b=2|#42>',
                '2 * 3 * 4 = 24',
                'Strike ~~no~~ ~yes~ and _italic_',
                'Run `npm *install* --save` now',
                'Channel <#C024BE7LR|general> and <!subteam^SAZ94GDB8|@admins>',
                'See <https://example.com/x> or <mailto:help@example.com|Support>',
                'So **double** and <https://example.com|*Important* link>',
            ];
            $markdowns = [
                '**Check** & <raw>',
                '[View](https://example.test/?a=1&b=2)',
                'Email iris@example.com or ping @iris',
                '~~removed~~ and _kept_',
            ];
            $paragraph = fn (string ...$spans): array => ['Paragraph' => array_map(fn (string $span): array => ['Text' => $span], $spans)];
            $cards = [
                [
                    'name' => 'pending_task',
                    'card' => ['kind' => 'Task', 'title' => 'Pending', 'fields' => [], 'body' => [], 'buttons' => [], 'fallback_url' => null],
                ],
                [
                    'name' => 'record_card',
                    'card' => [
                        'kind' => 'Record', 'title' => 'Table row draft',
                        'fields' => [['Table', 'Research & <Ops>'], ['Owner', "O'Reilly"]],
                        'body' => [
                            ['Bullet' => [['Text' => 'Review the draft']]],
                            $paragraph('Confirm before OpenCompany creates this row.'),
                            ['Code' => "SELECT *\nFROM draft_rows;\n-- a ```fence``` inside"],
                            ['Paragraph' => [['Bold' => 'Check'], ['Text' => ' & <raw> '], ['Link' => ['label' => 'docs', 'url' => 'https://example.test/docs']]]],
                        ],
                        'buttons' => [[['label' => 'Approve once', 'action' => ['Callback' => 'approve:fixture']], ['label' => 'Docs', 'action' => ['Link' => 'https://example.test/docs']]]],
                        'fallback_url' => 'https://example.test/records/1',
                    ],
                ],
                [
                    'name' => 'approval_card',
                    'card' => [
                        'kind' => ['Approval' => ['reason' => 'Share the approved incident summary.', 'source' => 'Iris & Forge', 'expires_in' => '30 minutes']],
                        'title' => 'Send <status> update',
                        'fields' => [['Workspace', 'R&D'], ['Risk', 'high']],
                        'body' => [],
                        'buttons' => [[['label' => 'Approve once', 'action' => ['Callback' => 'approve:fixture']], ['label' => 'Reject', 'action' => ['Callback' => 'reject:fixture']]]],
                        'fallback_url' => null,
                    ],
                ],
            ];

            // input => [why the recorded conversion is a defect, the corrected text].
            $fixedTexts = [
                'R&amp;D &lt; 5 &amp;&amp; &quot;x&quot; &gt; 3' => ['Slack escapes &, < and > before delivery; Chatogrator leaves all three encoded.', 'R&D < 5 && &quot;x&quot; > 3'],
                '<!here>: deploy at <!date^1392734382^{date_num} at {time}|February 18th, 2014 at 4:39 PM PST>' => ['A special mention loses its @ and a date marker becomes a link to a command string.', '@here: deploy at February 18th, 2014 at 4:39 PM PST'],
                'Ticket <https://example.test/issues/42?a=1&amp;b=2|#42>' => ['The link target keeps its escaped ampersand.', 'Ticket [#42](https://example.test/issues/42?a=1&b=2)'],
                '2 * 3 * 4 = 24' => ['Spaced asterisks become bold markers; Slack only bolds between delimiters that touch the text.', '2 * 3 * 4 = 24'],
                'Run `npm *install* --save` now' => ['Formatting is converted inside a code span.', 'Run `npm *install* --save` now'],
                'Channel <#C024BE7LR|general> and <!subteam^SAZ94GDB8|@admins>' => ['A user-group mention becomes a link to a command string.', 'Channel #general and @admins'],
                'See <https://example.com/x> or <mailto:help@example.com|Support>' => ['Mail links are skipped because the link pattern excludes @.', 'See https://example.com/x or [Support](mailto:help@example.com)'],
            ];
            $fixedMarkdown = [
                '**Check** & <raw>' => ['Chatogrator sends mrkdwn without escaping &, < and >; raw angle brackets become Slack link syntax.', '*Check* &amp; &lt;raw&gt;'],
                '[View](https://example.test/?a=1&b=2)' => ['Slack requires escaping literal ampersands in mrkdwn.', '<https://example.test/?a=1&amp;b=2|View>'],
                'Email iris@example.com or ping @iris' => ['Every @word is rewritten into a user mention, including the domain of an email address.', 'Email iris@example.com or ping @iris'],
            ];
            $fix = fn (array $case, array $fixed): array => isset($fixed[$case['input']]) ? $case + ['expected_fix' => ['reason' => $fixed[$case['input']][0], 'output' => $fixed[$case['input']][1]]] : $case;
            $plain = fn (string $text): array => ['type' => 'plain_text', 'text' => $text, 'emoji' => true];
            $mrkdwn = fn (string $text): array => ['type' => 'mrkdwn', 'text' => $text, 'verbatim' => true];
            $button = fn (string $label, string $value, int $index): array => ['type' => 'button', 'text' => $plain($label), 'value' => $value, 'action_id' => 'oc_0_'.$index];
            // A backtick run that would close its own fence cannot be escaped in mrkdwn.
            $fence = str_repeat("\u{02CB}", 3);
            $fixedCards = [
                'record_card' => [
                    'reason' => 'Text is sent unescaped, a callback id goes into action_id with no value, and a code block keeps the fence that closes it early.',
                    'blocks' => [
                        ['type' => 'header', 'text' => $plain('Table row draft')],
                        ['type' => 'section', 'fields' => [$mrkdwn("*Table*\nResearch &amp; &lt;Ops&gt;"), $mrkdwn("*Owner*\nO'Reilly")]],
                        ['type' => 'section', 'text' => $mrkdwn("• Review the draft\nConfirm before OpenCompany creates this row.")],
                        ['type' => 'section', 'text' => $mrkdwn("```\nSELECT *\nFROM draft_rows;\n-- a {$fence}fence{$fence} inside\n```")],
                        ['type' => 'section', 'text' => $mrkdwn('*Check* &amp; &lt;raw&gt; <https://example.test/docs|docs>')],
                        ['type' => 'divider'],
                        ['type' => 'actions', 'elements' => [$button('Approve once', 'approve:fixture', 0), ['type' => 'button', 'text' => $plain('Docs'), 'url' => 'https://example.test/docs', 'action_id' => 'oc_0_1']]],
                        ['type' => 'context', 'elements' => [$mrkdwn('<https://example.test/records/1|Open in OpenCompany>')]],
                    ],
                ],
                'approval_card' => [
                    'reason' => 'Text is sent unescaped and the opaque approval id goes into action_id with no value, so the app cannot resolve the approval.',
                    'blocks' => [
                        ['type' => 'header', 'text' => $plain('Approval needed')],
                        ['type' => 'section', 'text' => $mrkdwn('*Send &lt;status&gt; update*')],
                        ['type' => 'section', 'fields' => [
                            $mrkdwn("*From*\nIris &amp; Forge"),
                            $mrkdwn("*Why*\nShare the approved incident summary."),
                            $mrkdwn("*Button expiry*\n30 minutes"),
                            $mrkdwn("*Workspace*\nR&amp;D"),
                            $mrkdwn("*Risk*\nhigh"),
                        ]],
                        ['type' => 'divider'],
                        ['type' => 'actions', 'elements' => [$button('Approve once', 'approve:fixture', 0), $button('Reject', 'reject:fixture', 1)]],
                    ],
                ],
            ];

            return [
                'to_markdown' => array_map(fn (string $text): array => $fix(['input' => $text, 'php' => $converter->toMarkdown($text)], $fixedTexts), $slackTexts),
                'from_markdown' => array_map(fn (string $text): array => $fix(['input' => $text, 'php' => $converter->fromMarkdown($text)], $fixedMarkdown), $markdowns),
                'cards' => array_map(fn (array $case): array => [
                    'name' => $case['name'],
                    'card' => $case['card'],
                    'php' => (new SlackCardRenderer)->render($this->chatogratorCard($case['card'])),
                ] + (isset($fixedCards[$case['name']]) ? ['expected_fix' => $fixedCards[$case['name']]] : []), $cards),
            ];
        }

        /** Express a provider-neutral card with Chatogrator's own card elements. */
        private function chatogratorCard(array $spec): Card
        {
            $approval = is_array($spec['kind']) ? ($spec['kind']['Approval'] ?? null) : null;
            $card = Card::make($approval ? 'Approval needed' : $spec['title']);
            if ($approval) {
                $card->section(Text::bold($spec['title']));
            }
            $fields = [];
            if ($approval) {
                $fields['From'] = $approval['source'];
                $fields['Why'] = $approval['reason'];
                if ($approval['expires_in'] !== null) {
                    $fields['Button expiry'] = $approval['expires_in'];
                }
            }
            foreach ($spec['fields'] as [$label, $value]) {
                $fields[$label] = $value;
            }
            if ($fields) {
                $card->fields($fields);
            }
            $spans = fn (array $spans): string => implode('', array_map(fn (array $span): string => match (array_key_first($span)) {
                'Bold' => '**'.$span['Bold'].'**',
                'Italic' => '_'.$span['Italic'].'_',
                'Strike' => '~~'.$span['Strike'].'~~',
                'Code' => '`'.$span['Code'].'`',
                'Link' => '['.$span['Link']['label'].']('.$span['Link']['url'].')',
                default => (string) $span['Text'],
            }, $spans));
            $texts = [];
            foreach ($spec['body'] as $block) {
                $type = array_key_first($block);
                $texts[] = match ($type) {
                    'Heading' => Text::bold($spans($block[$type])),
                    'Quote' => Text::muted('> '.$spans($block[$type])),
                    'Code' => Text::make("```\n{$block[$type]}\n```"),
                    default => Text::make(($type === 'Bullet' ? '• ' : '').$spans($block[$type])),
                };
            }
            if ($texts) {
                $card->section(...$texts);
            }
            if ($spec['fallback_url'] !== null) {
                $card->link($spec['fallback_url'], 'Open in OpenCompany');
            }
            $actions = [];
            foreach ($spec['buttons'] as $row) {
                foreach ($row as $button) {
                    $actions[] = isset($button['action']['Link'])
                        ? LinkButton::make($button['action']['Link'], $button['label'])
                        : Button::make($button['action']['Callback'], $button['label']);
                }
            }
            if ($actions) {
                $card->actions(...$actions);
            }

            return $card;
        }

        /** Capture the actual Web API calls behind a fake Slack API. */
        private function outbound(): array
        {
            $posted = ['ok' => true, 'channel' => self::CHANNEL, 'ts' => self::TS, 'message' => ['type' => 'message', 'user' => self::BOT_USER_ID, 'text' => 'Hello world', 'ts' => self::TS]];
            $deleted = ['ok' => true, 'channel' => self::CHANNEL, 'ts' => self::TS];
            Http::preventStrayRequests();
            Http::fake([
                '*/chat.postMessage' => Http::sequence()->push($posted)->push($posted)->push($posted)->push(['ok' => false, 'error' => 'channel_not_found']),
                '*/chat.update' => Http::response(['ok' => true, 'channel' => self::CHANNEL, 'ts' => self::TS, 'text' => 'Updated text you carefully authored', 'message' => ['text' => 'Updated text you carefully authored', 'user' => self::BOT_USER_ID]]),
                '*/chat.delete' => Http::sequence()->push($deleted)->push(['ok' => false, 'error' => 'ratelimited'], 429, ['Retry-After' => 30]),
                '*/reactions.add' => Http::response(['ok' => true]),
                '*/reactions.remove' => Http::response(['ok' => true]),
                '*/files.getUploadURLExternal' => Http::response(['ok' => true, 'upload_url' => 'https://files.slack.com/upload/v1/P123ABC456/T123ABC456/F123ABC456/fixture', 'file_id' => 'F123ABC456']),
                'https://files.slack.com/upload/v1/*' => Http::response('', 200),
                '*/files.completeUploadExternal' => Http::response(['ok' => true, 'files' => [['id' => 'F123ABC456', 'title' => 'report.csv', 'created' => 1531763342]]]),
            ]);
            $adapter = $this->adapter();
            $channel = 'slack:'.self::CHANNEL.':';
            $thread = 'slack:'.self::CHANNEL.':'.self::TS;
            $pending = PostableMessage::card(Card::make('Pending'));

            $operations = [
                $this->operation('send_text', fn () => $adapter->postMessage($channel, PostableMessage::text('Tom & Jerry <3'))->toJSON()),
                $this->operation('send_thread_reply', fn () => $adapter->postMessage($thread, PostableMessage::text('In thread'))->toJSON()),
                $this->operation('send_card', fn () => $adapter->postMessage($channel, $pending)->toJSON()),
                $this->operation('edit_text', fn () => $adapter->editMessage($channel, self::TS, PostableMessage::text('Updated'))->toJSON()),
                $this->operation('edit_card', fn () => $adapter->editMessage($channel, self::TS, $pending)->toJSON()),
                $this->operation('delete', fn () => $adapter->deleteMessage($channel, self::TS)),
                $this->operation('add_reaction', fn () => $adapter->addReaction($channel, self::TS, 'eyes')),
                $this->operation('remove_reaction', fn () => $adapter->removeReaction($channel, self::TS, 'eyes')),
                $this->operation('send_file', fn () => $adapter->sendFile($thread, FileUpload::make('a,b,c', 'report.csv', 'text/csv'))?->toJSON()),
                $this->operation('rate_limited_delete', fn () => $adapter->deleteMessage($channel, self::TS)),
                $this->operation('rejected_send', fn () => $adapter->postMessage($channel, PostableMessage::text('Hello'))->toJSON()),
                $this->operation('invalid_thread', fn () => $adapter->postMessage('nope', PostableMessage::text('Hello'))->toJSON()),
            ];
            // name => [why the recorded behavior is a defect, the corrected result].
            $fixed = [
                'send_text' => ['Chatogrator sends mrkdwn without escaping &, < and >; a literal angle bracket becomes Slack link syntax.', fn (array $php): array => $this->withCall($php, ['text' => 'Tom &amp; Jerry &lt;3'])],
                'send_card' => ['Blocks are posted with an empty fallback text, which Slack shows in notifications and to screen readers.', fn (array $php): array => $this->withCall($php, ['text' => '*Pending*'])],
                'edit_text' => ["chat.update's documented response carries ts at the top level; Chatogrator reads only message.ts.", fn (array $php): array => $this->withId($php)],
                'send_file' => ['Slack documents form encoding for upload reservation and returns files rather than a message timestamp.', function (array $php): array {
                    $php['returned'] = null;
                    $php['calls'][0]['content_type'] = 'application/x-www-form-urlencoded';
                    $php['calls'][0]['data']['length'] = (string) $php['calls'][0]['data']['length'];
                    $php['calls'][1]['content_type'] = 'application/octet-stream';

                    return $php;
                }],
                'edit_card' => ["chat.update's documented response carries ts at the top level; Chatogrator reads only message.ts, and posts blocks with an empty fallback text.", fn (array $php): array => $this->withCall($this->withId($php), ['text' => '*Pending*'])],
                'rate_limited_delete' => ['A 429 with Retry-After is swallowed as an empty result.', fn (array $php): array => $this->withError($php, ['type' => 'rate_limited', 'retry_after' => 30])],
                'rejected_send' => ['Slack reports application errors as 200 with ok false; Chatogrator returns a message with an empty id.', fn (array $php): array => $this->withError($php, ['type' => 'rejected', 'code' => 200])],
            ];

            return ['operations' => array_map(fn (array $operation): array => isset($fixed[$operation['name']])
                ? $operation + ['expected_fix' => ['reason' => $fixed[$operation['name']][0], 'output' => $fixed[$operation['name']][1]($operation['php'])]]
                : $operation, $operations)];
        }

        /** The recorded operation with the first call's JSON body fields replaced. */
        private function withCall(array $php, array $fields): array
        {
            $php['calls'][0]['data'] = array_merge($php['calls'][0]['data'], $fields);

            return $php;
        }

        /** The recorded operation reporting the id of the message it updated. */
        private function withId(array $php): array
        {
            $php['returned']['id'] = self::TS;

            return $php;
        }

        /** The recorded operation failing the way the adapter must, instead of returning an empty result. */
        private function withError(array $php, array $error): array
        {
            return ['returned' => null, 'error' => $error] + $php;
        }

        /** Run one adapter operation and record exactly the HTTP requests it made. */
        private function operation(string $name, callable $run): array
        {
            $before = count(Http::recorded());
            try {
                $result = ['returned' => $run(), 'error' => null];
            } catch (ChatError $error) {
                $result = ['returned' => null, 'error' => ['class' => (new \ReflectionClass($error))->getShortName(), 'message' => $error->getMessage()]];
            }
            $calls = array_map(fn (array $pair): array => $this->wire($pair[0]), array_slice(Http::recorded()->values()->all(), $before));

            return ['name' => $name, 'php' => $result + ['calls' => array_values($calls)]];
        }

        /** URL, auth presence and decoded JSON body of one recorded HTTP request. */
        private function wire(RecordedRequest $request): array
        {
            $data = $request->data();

            return [
                'method' => $request->method(),
                'url' => $request->url(),
                'bearer' => $request->hasHeader('Authorization', 'Bearer '.self::BOT_TOKEN),
                'content_type' => $request->header('Content-Type')[0] ?? null,
                'data' => $data,
                'body' => $data === [] ? $request->body() : null,
            ];
        }

        private function signature(string $body, int $timestamp): string
        {
            return 'v0='.hash_hmac('sha256', "v0:{$timestamp}:{$body}", self::SIGNING_SECRET);
        }

        private function adapter(): SlackAdapter
        {
            return SlackAdapter::fromConfig([
                'bot_token' => self::BOT_TOKEN,
                'signing_secret' => self::SIGNING_SECRET,
                'bot_user_id' => self::BOT_USER_ID,
                'user_name' => 'opencompany',
            ]);
        }

        /** Regenerate only by explicit opt-in. The normal CI path verifies the checked-in snapshots. */
        private function record(string $name, array $fixture): void
        {
            $path = base_path("tests/conformance/slack/{$name}.json");
            $json = json_encode($fixture, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR)."\n";
            if (getenv('RECORD_SLACK_CONFORMANCE') === '1') {
                file_put_contents($path, $json);
            }
            $this->assertSame($json, file_get_contents($path), "Fixture {$name} differs from PHP");
        }
    }
}

namespace OpenCompany\Chatogrator\Adapters\Slack {

    use Tests\Feature\Conformance\SlackWireTest;

    /**
     * SlackCrypto reads PHP's time() for its five-minute replay window, and
     * that clock cannot be travelled. Freezing it in the adapter's own
     * namespace keeps the recorded signatures stable.
     */
    function freezeWireClock(): void
    {
        function time(): int
        {
            return SlackWireTest::NOW;
        }
    }
}
