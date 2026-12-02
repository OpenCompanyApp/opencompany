<?php

namespace Tests\Feature\Conformance;

use OpenCompany\Chatogrator\Adapters\GoogleChat\GoogleChatAdapter;
use OpenCompany\Chatogrator\Adapters\Teams\TeamsAdapter;
use OpenCompany\Chatogrator\Messages\Message;
use Tests\TestCase;

/** Records the PHP message projection without entering webhook auth or app dispatch. */
final class TeamsGoogleChatWireTest extends TestCase
{
    public function test_interaction_payloads_and_legacy_message_projection(): void
    {
        $base = [
            'serviceUrl' => 'https://smba.trafficmanager.net/amer/',
            'channelId' => 'msteams',
            'conversation' => ['id' => '19:demo@thread.tacv2;messageid=1700000000000', 'conversationType' => 'channel'],
            'channelData' => ['channel' => ['id' => '19:demo@thread.tacv2'], 'replyChain' => ['id' => '1700000000000']],
            'from' => ['id' => '29:sender', 'name' => 'Sam'],
            'recipient' => ['id' => '28:bot', 'name' => 'Review bot'],
            'timestamp' => '2025-02-01T10:00:00Z',
        ];
        $teams = [
            'message' => $base + ['type' => 'message', 'id' => '1700000000001', 'replyToId' => '1700000000000', 'textFormat' => 'plain', 'text' => '<at>Review bot</at> Check this', 'entities' => [['type' => 'mention', 'text' => '<at>Review bot</at>', 'mentioned' => ['id' => '28:bot']]]],
            'members' => array_replace($base, [
                'conversation' => ['id' => '19:demo@thread.tacv2', 'conversationType' => 'channel'],
                'channelData' => ['eventType' => 'teamMemberAdded', 'channel' => ['id' => '19:demo@thread.tacv2']],
            ]) + ['type' => 'conversationUpdate', 'id' => 'f:members', 'membersAdded' => [['id' => '28:bot'], ['id' => '29:guest']], 'membersRemoved' => [['id' => '29:former']]],
            'reaction' => $base + ['type' => 'messageReaction', 'id' => 'f:react', 'replyToId' => '1700000000001', 'reactionsAdded' => [['type' => 'like']], 'reactionsRemoved' => [['type' => 'heart']]],
            'execute' => $base + ['type' => 'invoke', 'name' => 'adaptiveCard/action', 'id' => 'f:execute', 'replyToId' => '1700000000001', 'value' => ['action' => ['type' => 'Action.Execute', 'verb' => 'opencompany_action', 'data' => ['actionId' => 'approve-123']], 'trigger' => 'manual']],
            'submit' => $base + ['type' => 'invoke', 'id' => 'f:submit', 'replyToId' => '1700000000001', 'value' => ['actionId' => 'approve-123']],
            'submit_message' => $base + ['type' => 'message', 'id' => 'f:submit-message', 'replyToId' => '1700000000001', 'value' => ['actionId' => 'approve-123']],
        ];
        $teamsMessage = TeamsAdapter::fromConfig(['bot_id' => '28:bot'])->parseMessage($teams['message']);
        $this->record('teams', $teams, $teamsMessage);

        $base = [
            'eventTime' => '2025-02-01T10:00:01.823Z',
            'space' => ['name' => 'spaces/AAA', 'spaceType' => 'SPACE', 'type' => 'ROOM'],
            'user' => ['name' => 'users/123', 'displayName' => 'Sam', 'type' => 'HUMAN'],
        ];
        $message = [
            'name' => 'spaces/AAA/messages/BBB.CCC',
            'text' => 'Check this',
            'createTime' => '2025-02-01T10:00:01.823Z',
            'thread' => ['name' => 'spaces/AAA/threads/BBB'],
            'sender' => $base['user'],
        ];
        $googleChat = [
            'message' => $base + ['type' => 'MESSAGE', 'message' => $message],
            'added' => $base + ['type' => 'ADDED_TO_SPACE'],
            'removed' => $base + ['type' => 'REMOVED_FROM_SPACE'],
            'click' => $base + ['type' => 'CARD_CLICKED', 'message' => $message, 'action' => ['actionMethodName' => 'opencompany_action', 'parameters' => [['key' => 'actionId', 'value' => 'approve-123']]]],
        ];
        $chatMessage = GoogleChatAdapter::fromConfig(['bot_user_id' => 'users/999'])->parseMessage($googleChat['message']);
        $this->record('google_chat', $googleChat, $chatMessage);
    }

    /** Keep the PHP projection separate from Rust-only protocol expectations. */
    private function record(string $provider, array $events, Message $message): void
    {
        $path = dirname(__DIR__, 3)."/tests/conformance/{$provider}/inbound.json";
        $encoded = json_encode([
            'events' => $events,
            'php_message' => ['id' => $message->id, 'text' => $message->text, 'actor' => $message->author->userId],
        ], JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES)."\n";
        if (getenv('RECORD_TEAMS_GOOGLE_CHAT_CONFORMANCE') === '1') {
            file_put_contents($path, $encoded);
        }
        self::assertSame(file_get_contents($path), $encoded);
    }
}
