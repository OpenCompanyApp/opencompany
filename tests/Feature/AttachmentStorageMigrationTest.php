<?php

namespace Tests\Feature;

use App\Models\Channel;
use App\Models\Document;
use App\Models\Message;
use App\Models\MessageAttachment;
use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Tests\TestCase;

/** Historical public blobs and previously private v1 chat uploads survive the move. */
class AttachmentStorageMigrationTest extends TestCase
{
    use RefreshDatabase;

    public function test_migration_moves_uploads_and_leaves_public_avatars_in_place(): void
    {
        $public = Storage::fake('public');
        $local = Storage::fake('local');
        $private = Storage::fake('attachments');
        $actor = User::factory()->create();
        $this->actingAs($actor);
        $workspace = $this->workspace->id;
        $document = Document::factory()->create(['id' => (string) Str::uuid(), 'workspace_id' => $workspace, 'author_id' => $actor->id]);
        $channel = Channel::factory()->create(['workspace_id' => $workspace, 'type' => 'public']);
        $message = Message::factory()->create(['author_id' => $actor->id, 'channel_id' => $channel->id]);

        $docPath = "{$workspace}/document-attachments/report.txt";
        $chatPath = "{$workspace}/message-attachments/legacy.txt";
        $stagedPath = "{$workspace}/message-attachments/staged.txt";
        $public->put($docPath, 'Legacy document');
        $public->put($chatPath, 'Legacy chat');
        $public->put('message-attachments/orphan.txt', 'Orphaned upload');
        $public->put('avatars/user.svg', '<svg/>');
        $local->put($stagedPath, 'Staged privately on v1');

        $fixture = [
            'uploaded_by_id' => $actor->id,
            'mime_type' => 'text/plain',
            'size' => 14,
        ];
        $doc = $document->attachments()->create($fixture + [
            'id' => (string) Str::uuid(), 'filename' => 'report.txt', 'original_name' => 'report.txt', 'url' => '/storage/'.$docPath,
        ]);
        $chat = $message->attachments()->create($fixture + [
            'id' => (string) Str::uuid(), 'filename' => 'legacy.txt', 'original_name' => 'legacy.txt', 'url' => '/storage/'.$chatPath,
        ]);
        $staged = MessageAttachment::create($fixture + [
            'id' => (string) Str::uuid(), 'channel_id' => $channel->id,
            'filename' => 'staged.txt', 'original_name' => 'staged.txt', 'url' => $stagedPath,
        ]);

        $migration = require database_path('migrations/2026_12_02_230000_privatize_attachments.php');
        $migration->up();
        $migration->up();

        $this->assertSame($docPath, $doc->fresh()->url);
        $this->assertSame($chatPath, $chat->fresh()->url);
        $this->assertSame($stagedPath, $staged->fresh()->url);
        $this->assertSame('Staged privately on v1', $private->get($stagedPath));
        $local->assertMissing($stagedPath);
        foreach ([$docPath, $chatPath, 'message-attachments/orphan.txt'] as $path) {
            $public->assertMissing($path);
        }
        $public->assertExists('avatars/user.svg');

        $this->get("/api/v1/workspaces/{$workspace}/documents/{$document->id}/attachments/{$doc->id}/download")
            ->assertStreamedContent('Legacy document');
        $this->get("/api/v1/workspaces/{$workspace}/channels/{$channel->id}/attachments/{$chat->id}")
            ->assertStreamedContent('Legacy chat');
        foreach ([$docPath, $chatPath, $stagedPath] as $path) {
            $this->assertContains($this->get('/storage/'.$path)->status(), [403, 404]);
        }
    }
}
