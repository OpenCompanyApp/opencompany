<?php

namespace Tests\Feature\Conformance;

use Closure;
use Illuminate\Http\Client\Request as RecordedRequest;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Http;
use OpenCompany\Chatogrator\Adapters\Discord\DiscordAdapter;
use OpenCompany\Chatogrator\Adapters\Discord\DiscordCardRenderer;
use OpenCompany\Chatogrator\Adapters\Discord\DiscordCrypto;
use OpenCompany\Chatogrator\Adapters\Discord\DiscordFormatConverter;
use OpenCompany\Chatogrator\Cards\Card;
use OpenCompany\Chatogrator\Cards\Elements\Divider;
use OpenCompany\Chatogrator\Cards\Elements\Image;
use OpenCompany\Chatogrator\Cards\Elements\Text;
use OpenCompany\Chatogrator\Cards\Interactive\Button;
use OpenCompany\Chatogrator\Cards\Interactive\LinkButton;
use OpenCompany\Chatogrator\Chat;
use OpenCompany\Chatogrator\Messages\Author;
use OpenCompany\Chatogrator\Messages\FileUpload;
use OpenCompany\Chatogrator\Messages\Message;
use OpenCompany\Chatogrator\Messages\PostableMessage;
use OpenCompany\Chatogrator\State\ArrayStateAdapter;
use OpenCompany\Chatogrator\Threads\Thread;
use Tests\TestCase;

/**
 * Records Chatogrator's Discord wire behavior: Ed25519 verification, the
 * interaction acknowledgements, gateway-message normalization, the embed and
 * component renderers, and the Bot REST calls. It stops at the wire boundary
 * before PHP dispatch jobs, ChatBridge routing, policy decisions or receipts.
 */
class DiscordWireTest extends TestCase
{
    private const JSON = JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR;

    private const API = 'https://discord.com/api/v10';

    private const TOKEN = 'fixture-bot-token';

    private const APPLICATION_ID = '1100000000000000001';

    private const GATEWAY_SECRET = 'fixture-gateway-secret';

    private const NOW = '1796223600';

    private const GUILD = '2900000000000000001';

    private const CHANNEL = '3100000000000000001';

    private const THREAD = '3100000000000000002';

    private const DM = '3400000000000000001';

    private const USER = '3750000000000000001';

    private const BOT_USER = '1100000000000000002';

    private const MESSAGE = '1300000000000000001';

    /** Signed by ed25519-dalek 2 with `SigningKey::from_bytes(&[0x0c; 32])` over self::NOW plus the vector body. */
    private const DALEK_PUBLIC_KEY = '0b513ad9b4924015ca0902ed079044d3ac5dbec2306f06948c10da8eb6e39f2d';

    private const DALEK_SIGNATURE = 'd8b7501f0f357d6c75715e77b766d9eb4c5732664adbd4bc43dbb04cad21c086ff14a83a5838ad292238f720b90e2e9ce96c764acd4ff1704643967056c5190d';

    public function test_discord_wire_contract(): void
    {
        $keys = $this->keys('opencompany discord conformance fixture');

        $this->record('crypto', $this->crypto($keys));
        $this->record('inbound', $this->inbound($keys));
        $this->record('render', $this->render());
        $this->record('outbound', $this->outbound($keys));
    }

    /** Check PHP's sodium verifier against both a sodium signature and one produced by ed25519-dalek. */
    private function crypto(array $keys): array
    {
        [$secretKey, $publicKey] = $keys;
        [, $otherPublic] = $this->keys('another application');
        $body = '{"type":1}';
        $signature = bin2hex(sodium_crypto_sign_detached(self::NOW.$body, $secretKey));
        $publicKey = bin2hex($publicKey);
        $vectors = [
            ['name' => 'sodium_signature', 'body' => $body, 'timestamp' => self::NOW, 'signature' => $signature, 'public_key' => $publicKey],
            ['name' => 'uppercase_hex', 'body' => $body, 'timestamp' => self::NOW, 'signature' => strtoupper($signature), 'public_key' => strtoupper($publicKey)],
            ['name' => 'dalek_signature', 'body' => $body, 'timestamp' => self::NOW, 'signature' => self::DALEK_SIGNATURE, 'public_key' => self::DALEK_PUBLIC_KEY],
            ['name' => 'tampered_body', 'body' => '{"type":2}', 'timestamp' => self::NOW, 'signature' => $signature, 'public_key' => $publicKey],
            ['name' => 'other_timestamp', 'body' => $body, 'timestamp' => '1796223601', 'signature' => $signature, 'public_key' => $publicKey],
            ['name' => 'wrong_public_key', 'body' => $body, 'timestamp' => self::NOW, 'signature' => $signature, 'public_key' => bin2hex($otherPublic)],
            ['name' => 'short_signature', 'body' => $body, 'timestamp' => self::NOW, 'signature' => 'abcd', 'public_key' => $publicKey],
            ['name' => 'non_hex_signature', 'body' => $body, 'timestamp' => self::NOW, 'signature' => str_repeat('zz', 64), 'public_key' => $publicKey],
            ['name' => 'empty_signature', 'body' => $body, 'timestamp' => self::NOW, 'signature' => '', 'public_key' => $publicKey],
            ['name' => 'empty_timestamp', 'body' => $body, 'timestamp' => '', 'signature' => $signature, 'public_key' => $publicKey],
            ['name' => 'short_public_key', 'body' => $body, 'timestamp' => self::NOW, 'signature' => $signature, 'public_key' => 'abcd'],
        ];

        return ['vectors' => array_map(fn (array $vector): array => [
            'php' => DiscordCrypto::verifySignature($vector['body'], $vector['signature'], $vector['timestamp'], $vector['public_key']),
        ] + $vector, $vectors)];
    }

    /** Sign with a deterministic synthetic key and run the webhook entrypoint through a real, unqueued Chat. */
    private function inbound(array $keys): array
    {
        [$secretKey, $fixturePublic] = $keys;
        [$otherSecret] = $this->keys('another application');
        $adapter = DiscordAdapter::fromConfig(self::config(bin2hex($fixturePublic)));
        $now = (int) self::NOW;
        $user = ['id' => self::USER, 'username' => 'iris', 'global_name' => 'Iris & Forge', 'avatar' => null, 'discriminator' => '0', 'public_flags' => 0];
        $member = ['user' => $user, 'roles' => [], 'premium_since' => null, 'pending' => false, 'nick' => null, 'mute' => false, 'deaf' => false, 'joined_at' => '2026-11-02T15:00:00.000000+00:00', 'flags' => 0];
        $bot = ['id' => self::BOT_USER, 'username' => 'OpenCompany', 'global_name' => null, 'bot' => true, 'avatar' => null, 'discriminator' => '0', 'public_flags' => 0];
        $interaction = ['application_id' => self::APPLICATION_ID, 'guild_id' => self::GUILD, 'channel_id' => self::CHANNEL, 'member' => $member, 'token' => 'fixture-interaction-token', 'version' => 1, 'app_permissions' => '277025508352', 'locale' => 'en-US', 'guild_locale' => 'en-US', 'context' => 0];
        $cardMessage = [
            'id' => self::MESSAGE, 'channel_id' => self::CHANNEL, 'guild_id' => self::GUILD, 'type' => 20, 'author' => $bot,
            'content' => '', 'timestamp' => '2026-12-02T15:00:00.000000+00:00', 'edited_timestamp' => null, 'tts' => false,
            'mention_everyone' => false, 'mentions' => [], 'mention_roles' => [], 'attachments' => [],
            'embeds' => [['title' => 'Send status update', 'color' => 5793266, 'fields' => [['name' => 'Workspace', 'value' => 'R&D', 'inline' => true]]]],
            'components' => [['type' => 1, 'components' => [['type' => 2, 'style' => 2, 'label' => 'Approve', 'custom_id' => 'approve:fixture']]]],
            'pinned' => false, 'flags' => 0,
        ];
        $interactions = [
            'ping' => ['id' => '1200000000000000000', 'application_id' => self::APPLICATION_ID, 'token' => 'fixture-interaction-token.0', 'type' => 1],
            'application_command' => $interaction + ['id' => '1200000000000000001', 'type' => 2, 'data' => ['id' => '1000000000000000001', 'name' => 'status', 'type' => 1, 'options' => [['type' => 3, 'name' => 'agent', 'value' => 'Iris']]]],
            // Nested subcommand options carry no top-level value, so PHP drops every argument.
            'nested_command' => $interaction + ['id' => '1200000000000000002', 'type' => 2, 'data' => ['id' => '1000000000000000002', 'name' => 'oc', 'type' => 1, 'options' => [
                ['type' => 2, 'name' => 'agent', 'options' => [['type' => 1, 'name' => 'run', 'options' => [['type' => 3, 'name' => 'name', 'value' => 'Iris']]]]],
            ]]],
            'typed_options' => $interaction + ['id' => '1200000000000000003', 'type' => 2, 'data' => ['id' => '1000000000000000003', 'name' => 'tune', 'type' => 1, 'options' => [
                ['type' => 4, 'name' => 'limit', 'value' => 5], ['type' => 5, 'name' => 'notify', 'value' => true], ['type' => 10, 'name' => 'ratio', 'value' => 0.5],
            ]]],
            'dm_command' => ['id' => '1200000000000000004', 'application_id' => self::APPLICATION_ID, 'channel_id' => self::DM, 'user' => $user, 'token' => 'fixture-interaction-token', 'version' => 1, 'locale' => 'en-US', 'type' => 2, 'data' => ['id' => '1000000000000000001', 'name' => 'status', 'type' => 1]],
            'thread_command' => ['channel_id' => self::THREAD, 'channel' => ['id' => self::THREAD, 'name' => 'deploy-release', 'type' => 11]] + $interaction + ['id' => '1200000000000000005', 'type' => 2, 'data' => ['id' => '1000000000000000001', 'name' => 'status', 'type' => 1]],
            'component_button' => $interaction + ['id' => '1200000000000000006', 'type' => 3, 'data' => ['custom_id' => 'approve:fixture', 'component_type' => 2], 'message' => $cardMessage],
            'component_select' => $interaction + ['id' => '1200000000000000007', 'type' => 3, 'data' => ['custom_id' => 'assignee', 'component_type' => 3, 'values' => ['iris', 'forge']], 'message' => $cardMessage],
            'autocomplete' => $interaction + ['id' => '1200000000000000008', 'type' => 4, 'data' => ['id' => '1000000000000000001', 'name' => 'status', 'type' => 1, 'options' => [['type' => 3, 'name' => 'agent', 'value' => 'Ir', 'focused' => true]]]],
            'modal_submit' => $interaction + ['id' => '1200000000000000009', 'type' => 5, 'data' => ['custom_id' => 'issue:create', 'components' => [
                ['type' => 1, 'components' => [['type' => 4, 'custom_id' => 'title', 'value' => 'Fix login', 'style' => 1]]],
                ['type' => 1, 'components' => [['type' => 4, 'custom_id' => 'notes', 'value' => 'Fails **after** lunch', 'style' => 2]]],
            ]]],
            'unknown_type' => $interaction + ['id' => '1200000000000000010', 'type' => 7, 'data' => ['custom_id' => 'future']],
        ];

        $cases = [];
        foreach ($interactions as $name => $payload) {
            $body = json_encode($payload, self::JSON);
            $headers = $this->sign($secretKey, self::NOW, $body);
            $cases[] = $this->case($name, $this->webhook($adapter, $body, $headers), ['body_file' => "inbound/{$name}.json", '_body' => $body, 'headers' => $headers, 'received_at' => $now]);
        }

        // Rejections PHP decides before or after verification, plus a replayed stale timestamp it still accepts.
        $ping = json_encode($interactions['ping'], self::JSON);
        $rejections = [
            'missing_headers' => [],
            'bad_signature_format' => ['X-Signature-Ed25519' => 'abcd', 'X-Signature-Timestamp' => self::NOW],
            'wrong_key' => $this->sign($otherSecret, self::NOW, $ping),
            // PHP has no replay window: any correctly signed request is accepted however old its timestamp.
            'stale_timestamp' => $this->sign($secretKey, (string) ($now - 1400), $ping),
        ];
        foreach ($rejections as $name => $headers) {
            $cases[] = $this->case($name, $this->webhook($adapter, $ping, $headers), ['body_file' => 'inbound/ping.json', '_body' => $ping, 'headers' => $headers, 'received_at' => $now]);
        }
        $invalid = $this->sign($secretKey, self::NOW, '{"type":');
        $cases[] = $this->case('invalid_json', $this->webhook($adapter, '{"type":', $invalid), ['body' => '{"type":', 'headers' => $invalid, 'received_at' => $now]);

        // Gateway events arrive from the app's own bridge, authenticated by a shared secret instead of Ed25519.
        $gatewayHeaders = $this->gateway(self::GATEWAY_SECRET);
        $badSecret = $this->gateway('not-the-secret');
        $badBody = json_encode(['type' => 'gateway_event', 'event' => 'MESSAGE_CREATE', 'data' => []], self::JSON);
        $cases[] = $this->case('gateway_bad_secret', $this->webhook($adapter, $badBody, $badSecret), ['body' => $badBody, 'headers' => $badSecret, 'received_at' => $now]);

        $author = $user + ['member' => $member];
        $message = [
            'id' => self::MESSAGE, 'channel_id' => self::CHANNEL, 'guild_id' => self::GUILD, 'author' => $author, 'content' => '', 'timestamp' => '2026-12-02T15:00:00.000000+00:00',
            'edited_timestamp' => null, 'tts' => false, 'mention_everyone' => false, 'mentions' => [], 'mention_roles' => [], 'attachments' => [],
            'components' => [], 'embeds' => [], 'nonce' => '1300000000000000000', 'pinned' => false, 'type' => 0, 'flags' => 0,
        ];
        $events = [
            'message_create' => ['MESSAGE_CREATE', array_replace($message, [
                'content' => 'Please review **PR #42** ~~today~~ and ping <@!'.self::BOT_USER.'> in <#'.self::CHANNEL.'> about ||the delay|| at <t:1796223600:F>',
                'mentions' => [$bot],
                'message_reference' => ['type' => 0, 'message_id' => '1300000000000000000', 'channel_id' => self::CHANNEL, 'guild_id' => self::GUILD],
            ])],
            'message_create_thread' => ['MESSAGE_CREATE', [
                'id' => '1300000000000000002', 'channel_id' => self::THREAD, 'guild_id' => self::GUILD, 'author' => $author, 'content' => 'Logs attached', 'timestamp' => '2026-12-02T15:05:00.000000+00:00',
                'edited_timestamp' => null, 'tts' => false, 'mention_everyone' => false, 'mentions' => [], 'mention_roles' => [], 'components' => [], 'embeds' => [], 'pinned' => false, 'type' => 0, 'flags' => 0,
                'attachments' => [
                    ['id' => '1400000000000000001', 'filename' => 'deploy.png', 'size' => 5421, 'url' => 'https://cdn.discordapp.com/attachments/3100000000000000002/1400000000000000001/deploy.png?ex=682c0f3d&is=682abebd&hm=2481f30dd67f503f54d020ae3b5533b9987fae4e55f2b4e3926e08a3fae4e55f2&', 'proxy_url' => 'https://media.discordapp.net/attachments/3100000000000000002/1400000000000000001/deploy.png?ex=682c0f3d&is=682abebd&hm=2481f30dd67f503f54d020ae3b5533b9987fae4e55f2b4e3926e08a3fae4e55f2&', 'content_type' => 'image/png', 'width' => 640, 'height' => 480],
                    ['id' => '1400000000000000002', 'filename' => 'build.log', 'size' => 90368, 'url' => 'https://cdn.discordapp.com/attachments/3100000000000000002/1400000000000000002/build.log', 'proxy_url' => 'https://media.discordapp.net/attachments/3100000000000000002/1400000000000000002/build.log', 'content_type' => 'text/plain'],
                ],
            ]],
            'message_create_dm' => ['MESSAGE_CREATE', [
                'id' => '1300000000000000003', 'channel_id' => self::DM, 'author' => $author, 'content' => 'What is the status of GIN-2835?', 'timestamp' => '2026-12-02T15:10:00.000000+00:00',
                'edited_timestamp' => null, 'tts' => false, 'mention_everyone' => false, 'mentions' => [], 'mention_roles' => [], 'attachments' => [], 'components' => [], 'embeds' => [],
                'nonce' => '1300000000000000000', 'pinned' => false, 'type' => 0, 'flags' => 0,
            ]],
            // A webhook author is not a human account, but PHP reports it as a regular user.
            'message_create_webhook' => ['MESSAGE_CREATE', [
                'id' => '1300000000000000004', 'channel_id' => self::CHANNEL, 'guild_id' => self::GUILD, 'webhook_id' => '1500000000000000001', 'application_id' => '1600000000000000001',
                'author' => ['id' => '1500000000000000001', 'username' => 'CI', 'global_name' => null, 'discriminator' => '0000', 'avatar' => null, 'public_flags' => 0],
                'content' => 'Build 42 passed', 'timestamp' => '2026-12-02T15:15:00.000000+00:00', 'edited_timestamp' => null, 'tts' => false, 'mention_everyone' => false,
                'mentions' => [], 'mention_roles' => [], 'attachments' => [], 'components' => [], 'embeds' => [], 'pinned' => false, 'type' => 0, 'flags' => 0,
            ]],
            'message_update' => ['MESSAGE_UPDATE', array_replace($message, ['content' => 'Please review PR #42 **today**', 'edited_timestamp' => '2026-12-02T15:20:00.000000+00:00', 'flags' => 8])],
            'message_delete' => ['MESSAGE_DELETE', ['id' => self::MESSAGE, 'channel_id' => self::CHANNEL, 'guild_id' => self::GUILD, 'type' => 0]],
            'reaction_add' => ['MESSAGE_REACTION_ADD', ['user_id' => self::USER, 'channel_id' => self::CHANNEL, 'message_id' => self::MESSAGE, 'guild_id' => self::GUILD, 'member' => $member, 'emoji' => ['id' => null, 'name' => '👍']]],
            // Addressing a custom emoji reaction needs its id; PHP keeps only the name.
            'reaction_add_custom' => ['MESSAGE_REACTION_ADD', ['user_id' => self::USER, 'channel_id' => self::CHANNEL, 'message_id' => self::MESSAGE, 'guild_id' => self::GUILD, 'member' => $member, 'emoji' => ['id' => '7200000000000000001', 'name' => 'party']]],
            'reaction_remove' => ['MESSAGE_REACTION_REMOVE', ['user_id' => self::USER, 'channel_id' => self::DM, 'message_id' => '1300000000000000003', 'emoji' => ['id' => null, 'name' => '👍']]],
            'thread_create' => ['THREAD_CREATE', ['id' => '3100000000000000003', 'parent_id' => self::CHANNEL, 'guild_id' => self::GUILD, 'type' => 11, 'name' => 'Deploy release', 'archived' => false, 'locked' => false]],
        ];
        foreach ($events as $name => [$event, $data]) {
            $body = json_encode(['type' => 'gateway_event', 'event' => $event, 'data' => $data], self::JSON);
            $cases[] = $this->case($name, $this->webhook($adapter, $body, $gatewayHeaders), ['body_file' => "inbound/{$name}.json", '_body' => $body, 'headers' => $gatewayHeaders, 'received_at' => $now]);
        }

        return ['keys' => ['public_key' => bin2hex($fixturePublic), 'gateway_secret' => self::GATEWAY_SECRET], 'cases' => $cases];
    }

    /** Compare PHP's text projection, the passthrough markdown converter, and the embed/component card renderer. */
    private function render(): array
    {
        $converter = new DiscordFormatConverter;
        $texts = [
            'plain' => 'Deploy **release 1.2.0** to *production* with ~~rollback~~ ready; see [runbook](https://example.test/runbook) or `run.sh`.',
            'discord_syntax' => 'Ping <@!'.self::USER.'> and <@'.self::BOT_USER.'>, in <#'.self::CHANNEL.'>, role <@&2900000000000000005>, emoji <:party:7200000000000000001> and <a:wave:7200000000000000002>, at <t:1796223600:F> or <t:1796223600>, spoiler ||secret||.',
            'untouched' => '__underline__ ```js'."\n".'console.log("<@'.self::USER.'>");'."\n".'``` _italic_ [unclosed](https://example.test/a) [**both**](https://example.test/b)',
        ];
        $markdown = [
            'plain' => "**✅ Approved**\n\n**Send status update**\nBy: Iris & Forge",
            // PHP wraps every @handle in mention brackets and escapes nothing, so echoed user text can ping a server.
            'mention' => 'Hello @Iris & <@'.self::USER.'>: *done* @everyone',
        ];
        $cards = [
            'task' => self::taskCard(),
            'record' => ['title' => 'Table row draft', 'elements' => [
                ['type' => 'section', 'elements' => [['type' => 'text', 'content' => 'Confirm before OpenCompany creates this row.']]],
                ['type' => 'card_link', 'url' => 'https://example.test/tables/rows/9', 'label' => 'Open the row'],
            ]],
        ];
        $renderer = new DiscordCardRenderer;

        return [
            'plain_text' => array_map(fn (string $content): array => ['content' => $content, 'php' => $converter->toPlainText($content)], array_values($texts)),
            'markdown' => array_map(fn (string $source): array => ['markdown' => $source, 'php' => $converter->fromMarkdown($source)], array_values($markdown)),
            'cards' => array_map(fn (string $name, array $spec): array => ['name' => $name, 'card' => $spec, 'php' => $renderer->render($this->card($spec))], array_keys($cards), array_values($cards)),
        ];
    }

    /** Capture the actual Bot REST requests with a fake Discord API, including the 429 PHP ignores. */
    private function outbound(array $keys): array
    {
        $adapter = DiscordAdapter::fromConfig(self::config(bin2hex($keys[1])));
        $thread = $adapter->encodeThreadId(['guildId' => self::GUILD, 'channelId' => self::CHANNEL]);
        $inThread = $adapter->encodeThreadId(['guildId' => self::GUILD, 'channelId' => self::CHANNEL, 'threadId' => self::THREAD]);
        $limitedHeaders = [
            'Retry-After' => '2', 'X-RateLimit-Limit' => '5', 'X-RateLimit-Remaining' => '0', 'X-RateLimit-Reset' => '1796223601.25',
            'X-RateLimit-Reset-After' => '1.25', 'X-RateLimit-Bucket' => 'a1b2c3d4e5', 'X-RateLimit-Scope' => 'user',
        ];
        $limitedBody = ['message' => 'You are being rate limited.', 'retry_after' => 1.25, 'global' => false, 'code' => 0];
        $sent = ['id' => self::MESSAGE, 'channel_id' => self::CHANNEL, 'content' => '', 'author' => self::BOT_USER, 'attachments' => [], 'embeds' => [], 'mentions' => [], 'mention_roles' => [], 'pinned' => false, 'type' => 0, 'timestamp' => '2026-12-02T15:00:00.000000+00:00', 'edited_timestamp' => null, 'flags' => 0, 'components' => [], 'tts' => false];

        Http::preventStrayRequests();
        Http::fake(function (RecordedRequest $request) use ($limitedBody, $limitedHeaders, $sent) {
            if (str_ends_with($request->url(), '/reactions/%F0%9F%91%80/@me')) {
                return Http::response($limitedBody, 429, $limitedHeaders);
            }

            // Reactions, deletes and typing return no body on Discord.
            return $request->method() === 'DELETE' || $request->method() === 'PUT' || str_ends_with($request->url(), '/typing')
                ? Http::response('', 204)
                : Http::response($sent, 200);
        });

        $calls = [
            'post_text' => fn () => $adapter->postMessage($thread, PostableMessage::text('Compacting conversation memory...')),
            'post_markdown' => fn () => $adapter->postMessage($thread, PostableMessage::markdown("**✅ Approved**\n\n**Send status update**\nBy: Iris & Forge")),
            'post_unescaped_text' => fn () => $adapter->postMessage($thread, PostableMessage::text('Hello @Iris & <@'.self::USER.'>: *done*')),
            'post_card' => fn () => $adapter->postMessage($thread, PostableMessage::card($this->card(self::taskCard()))),
            'edit_markdown' => fn () => $adapter->editMessage($thread, self::MESSAGE, PostableMessage::markdown("**✅ Rejected**\n\n**Send status update**")),
            // PHP ignores the thread part when choosing the channel for a post.
            'post_to_thread' => fn () => $adapter->postMessage($inThread, PostableMessage::text('Reply inside the thread')),
            'delete' => fn () => $adapter->deleteMessage($thread, self::MESSAGE),
            'react' => fn () => $adapter->addReaction($thread, self::MESSAGE, '👍'),
            'react_custom' => fn () => $adapter->addReaction($thread, self::MESSAGE, 'party:7200000000000000001'),
            'unreact' => fn () => $adapter->removeReaction($thread, self::MESSAGE, '👍'),
            'typing' => fn () => $adapter->startTyping($thread),
            'send_file' => fn () => $adapter->sendFile($thread, FileUpload::fromContent("Release notes\n- fixed the login flow", 'notes.txt', 'text/plain', 'Release notes')),
        ];
        $sentIds = [];
        foreach ($calls as $name => $call) {
            $sentIds[$name] = $call()?->id;
        }
        // PHP has no rate-limit handling: the 429 body is parsed like any other and the call returns normally.
        $adapter->addReaction($thread, self::MESSAGE, '👀');

        $names = array_keys($calls + ['rate_limited' => null]);

        return [
            'requests' => Http::recorded()->values()->map(fn (array $pair, int $index) => array_filter([
                'name' => $names[$index],
                'sent_id' => $sentIds[$names[$index]] ?? null,
                'php_status' => $pair[1]->status(),
            ] + $this->snapshot($pair[0]), fn ($value) => $value !== [] && $value !== null))->all(),
            // The Rust adapter classifies the rate-limited reaction instead of ignoring the response.
            'rate_limit' => [
                'response' => ['status' => 429, 'headers' => $limitedHeaders, 'json' => $limitedBody],
                'php' => ['returned_normally' => true],
            ],
        ];
    }

    /** The card PHP renders for the fixture: sections, a divider, fields, and a mixed button row. */
    private static function taskCard(): array
    {
        return ['title' => 'Deploy release', 'subtitle' => 'Production', 'elements' => [
            ['type' => 'section', 'elements' => [
                ['type' => 'text', 'content' => 'Ship version 1.2.0 to production'],
                ['type' => 'text', 'content' => 'Approves the pipeline run', 'style' => 'muted'],
                ['type' => 'text', 'content' => 'Owner: Forge', 'style' => 'bold'],
                ['type' => 'divider'],
            ]],
            ['type' => 'fields', 'fields' => ['Environment' => 'production', 'Risk' => 'high']],
            ['type' => 'divider'],
            ['type' => 'actions', 'actions' => [
                ['type' => 'button', 'action_id' => 'deploy:approve', 'label' => 'Approve'],
                ['type' => 'button', 'action_id' => 'deploy:reject', 'label' => 'Reject'],
                ['type' => 'link', 'url' => 'https://example.test/deploys/1', 'label' => 'Run details'],
            ]],
        ]];
    }

    /** Build Chatogrator's card from the provider-neutral descriptor stored in the fixture. */
    private function card(array $spec): Card
    {
        $card = Card::make($spec['title']);
        if (isset($spec['subtitle'])) {
            $card = $card->subtitle($spec['subtitle']);
        }
        foreach ($spec['elements'] as $element) {
            $card = match ($element['type']) {
                'section' => $card->section(...array_map($this->element(...), $element['elements'])),
                'divider' => $card->divider(),
                'fields' => $card->fields($element['fields']),
                'card_link' => $card->link($element['url'], $element['label']),
                'actions' => $card->actions(...array_map($this->action(...), $element['actions'])),
            };
        }

        return $card;
    }

    private function element(array $spec): Text|Divider|Image
    {
        return match ($spec['type']) {
            'text' => new Text($spec['content'], $spec['style'] ?? 'plain'),
            'divider' => new Divider,
            'image' => new Image($spec['url'], $spec['alt'] ?? null),
        };
    }

    private function action(array $spec): Button|LinkButton
    {
        if ($spec['type'] === 'link') {
            return LinkButton::make($spec['url'], $spec['label']);
        }
        $button = Button::make($spec['action_id'], $spec['label']);

        return isset($spec['style']) ? $button->{$spec['style']}() : $button;
    }

    /** Deterministic Ed25519 key pair so recorded signatures never change between runs. */
    private function keys(string $purpose): array
    {
        $pair = sodium_crypto_sign_seed_keypair(hash('sha256', $purpose, true));

        return [sodium_crypto_sign_secretkey($pair), sodium_crypto_sign_publickey($pair)];
    }

    private static function config(string $publicKey): array
    {
        return ['bot_token' => self::TOKEN, 'public_key' => $publicKey, 'application_id' => self::APPLICATION_ID, 'gateway_secret' => self::GATEWAY_SECRET];
    }

    private static function sign(string $secretKey, string $timestamp, string $body): array
    {
        return ['X-Signature-Ed25519' => bin2hex(sodium_crypto_sign_detached($timestamp.$body, $secretKey)), 'X-Signature-Timestamp' => $timestamp];
    }

    private static function gateway(string $secret): array
    {
        return ['X-Gateway-Source' => 'discord-gateway', 'X-Gateway-Secret' => $secret, 'Content-Type' => 'application/json'];
    }

    private static function request(string $body, array $headers): Request
    {
        $server = ['CONTENT_TYPE' => 'application/json'];
        foreach ($headers as $name => $value) {
            $server['HTTP_'.strtoupper(str_replace('-', '_', $name))] = $value;
        }

        return Request::create('/api/webhooks/chat/discord', 'POST', [], [], [], $server, $body);
    }

    /** One webhook delivery with every Chat handler PHP can reach from the Discord adapter. */
    private function webhook(DiscordAdapter $adapter, string $body, array $headers): array
    {
        $dispatched = [];
        $chat = Chat::make('discord-fixture')->adapter('discord', $adapter)->state(new ArrayStateAdapter);
        $reaction = function (string $type) use (&$dispatched): Closure {
            return function (object $event) use (&$dispatched, $type): void {
                $dispatched[$type] = ['type' => $type] + $this->fields($event, ['threadId', 'messageId', 'emoji', 'rawEmoji']) + ['user' => $this->author($event->user)];
            };
        };
        $chat
            ->onNewMessage('/.*/', function (Thread $thread, Message $message) use (&$dispatched): void {
                $dispatched['message'] = ['thread_id' => $thread->id, 'formatted' => $message->formatted] + $message->toJSON();
            })
            ->onSlashCommand(function (object $event) use (&$dispatched): void {
                $dispatched['slash_command'] = $this->fields($event, ['command', 'text', 'userId', 'channelId', 'threadId', 'triggerId', 'interactionToken']);
            })
            ->onAction(function (object $event) use (&$dispatched): void {
                $dispatched['action'] = $this->fields($event, ['actionId', 'value', 'values', 'componentType', 'threadId', 'triggerId', 'interactionToken']) + ['user' => $this->author($event->user)];
            })
            ->onModalSubmit(function (object $event) use (&$dispatched): null {
                $dispatched['modal_submit'] = $this->fields($event, ['callbackId', 'values', 'threadId', 'triggerId', 'interactionToken']) + ['user' => $this->author($event->user)];

                return null;
            })
            ->onMessageEdited(function (object $event) use (&$dispatched): void {
                $dispatched['message_edited'] = $this->fields($event, ['threadId', 'messageId']) + ['content' => $event->message['content'] ?? null];
            })
            ->onMessageDeleted(function (object $event) use (&$dispatched): void {
                $dispatched['message_deleted'] = $this->fields($event, ['threadId', 'messageId']);
            })
            ->onReactionAdded($reaction('reaction_added'))
            ->onReactionRemoved($reaction('reaction_removed'));

        $response = $adapter->handleWebhook(self::request($body, $headers), $chat);
        $content = $response->getContent();

        return ['status' => $response->getStatusCode(), 'json' => $content === '' ? null : json_decode($content, true, flags: JSON_THROW_ON_ERROR), 'dispatched' => $dispatched];
    }

    private function case(string $name, array $result, array $extra): array
    {
        // An absent `dispatched` key means no handler fired.
        return array_filter([
            'name' => $name,
            'php' => ['status' => $result['status'], 'json' => $result['json']],
            'dispatched' => $result['dispatched'],
        ] + $extra, fn ($value) => $value !== [] && $value !== null);
    }

    private function snapshot(RecordedRequest $request): array
    {
        $snapshot = ['method' => $request->method(), 'url' => $request->url(), 'authorization' => $request->header('Authorization')[0] ?? null];
        if ($request->isJson()) {
            // Laravel encodes "no fields" as an empty JSON array for PUT and POST calls without parameters.
            $snapshot['body'] = $request->data() === [] ? null : $request->data();
        }
        if ($request->isMultipart()) {
            $files = [];
            $fields = [];
            foreach ($request->data() as $part) {
                if (isset($part['filename'])) {
                    $files[] = ['field' => $part['name'], 'filename' => $part['filename'], 'contents' => $part['contents']];
                } else {
                    $fields[$part['name']] = json_decode($part['contents'], true, flags: JSON_THROW_ON_ERROR);
                }
            }
            $snapshot['multipart'] = ['fields' => $fields, 'files' => $files];
        }

        return $snapshot;
    }

    /** Regenerate only by explicit opt-in. The normal CI path verifies the checked-in snapshots. */
    private function record(string $name, array $fixture): void
    {
        $directory = base_path('tests/conformance/discord');
        if (! is_dir("{$directory}/inbound") && ! mkdir("{$directory}/inbound", 0777, true) && ! is_dir("{$directory}/inbound")) {
            $this->fail("Could not create {$directory}/inbound");
        }
        // Only the inbound fixture owns body files; removing stale ones belongs to its own pass.
        $bodies = isset($fixture['cases']) ? [] : null;
        foreach ($fixture['cases'] ?? [] as $index => $case) {
            if (isset($case['body_file'])) {
                $bodies[$case['body_file']] = true;
                $message = "Fixture {$case['body_file']} differs from PHP";
                $this->assertSame($case['_body'], $this->file("{$directory}/{$case['body_file']}", $case['_body']), $message);
            }
            unset($fixture['cases'][$index]['_body']);
        }
        if ($bodies !== null && getenv('RECORD_DISCORD_CONFORMANCE') === '1') {
            foreach (glob("{$directory}/inbound/*.json") ?: [] as $stale) {
                if (! isset($bodies[basename(dirname($stale)).'/'.basename($stale)])) {
                    unlink($stale);
                }
            }
        }
        $json = json_encode($fixture, self::JSON)."\n";
        $this->assertSame($json, $this->file("{$directory}/{$name}.json", $json), "Fixture {$name} differs from PHP");
    }

    private function file(string $path, string $contents): string
    {
        if (getenv('RECORD_DISCORD_CONFORMANCE') === '1') {
            file_put_contents($path, $contents);
        }

        return file_get_contents($path);
    }

    private function fields(object $event, array $keys): array
    {
        return array_intersect_key($event->getArrayCopy(), array_flip($keys));
    }

    private function author(Author $author): array
    {
        return ['userId' => $author->userId, 'userName' => $author->userName, 'fullName' => $author->fullName, 'isBot' => $author->isBot, 'isMe' => $author->isMe];
    }
}
