<?php

namespace Tests\Feature\Api\V1;

use App\Models\Document;
use App\Models\DocumentPermission;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use App\Services\Memory\DocumentIndexingService;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Storage;
use Illuminate\Testing\TestResponse;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Verifies the public Docs contract, including ACL concealment and lost-update protection. */
class DocsContractTest extends TestCase
{
    use AssertsOpenApi, RefreshDatabase;

    private const COLLECTION = '/workspaces/{workspace}/documents';

    private const DOCUMENT = self::COLLECTION.'/{document}';

    private const COMMENTS = self::DOCUMENT.'/comments';

    private const VERSIONS = self::DOCUMENT.'/versions';

    private const ATTACHMENTS = self::DOCUMENT.'/attachments';

    private string $base;

    protected function setUp(): void
    {
        parent::setUp();
        $this->base = '/api/v1/workspaces/'.$this->workspace->id.'/documents';
    }

    public function test_document_tree_crud_and_batch_restore(): void
    {
        $this->actingAs(User::factory()->create());
        $this->assertOpenApi($this->postJson($this->base, ['title' => '']), 'POST', self::COLLECTION, 422)
            ->assertJsonValidationErrors('title');
        $folder = $this->createDocument(['title' => 'Team', 'is_folder' => true]);
        $document = $this->createDocument(['title' => 'Plan', 'content' => '<p>Draft</p>', 'content_format' => 'html']);
        $id = $document->json('id');
        $folderId = $folder->json('id');
        $url = $this->base.'/'.$id;

        $this->assertOpenApi($this->getJson($url), 'GET', self::DOCUMENT, 200)
            ->assertJsonPath('content', '<p>Draft</p>')->assertJsonPath('content_format', 'html');
        $this->assertOpenApi($this->patchJson($url, ['parent_id' => $folderId, 'title' => 'Roadmap']), 'PATCH', self::DOCUMENT, 200)
            ->assertJsonPath('parent_id', $folderId)->assertJsonPath('title', 'Roadmap');
        $this->assertOpenApi($this->patchJson($this->base.'/'.$folderId, ['parent_id' => $folderId]), 'PATCH', self::DOCUMENT, 422)
            ->assertJsonValidationErrors('parent_id');

        $this->assertOpenApi($this->getJson($this->base.'?parent_id='.$folderId), 'GET', self::COLLECTION, 200)
            ->assertJsonCount(1, 'data')->assertJsonPath('data.0.id', $id)->assertJsonMissingPath('data.0.content');
        $this->assertOpenApi($this->deleteJson($this->base.'/'.$folderId), 'DELETE', self::DOCUMENT, 204);
        $this->assertOpenApi($this->getJson($url), 'GET', self::DOCUMENT, 404);
        $this->assertOpenApi($this->getJson($this->base.'?state=trashed'), 'GET', self::COLLECTION, 200)->assertJsonCount(2, 'data');
        $this->assertOpenApi($this->postJson($url.'/restore'), 'POST', self::DOCUMENT.'/restore', 404);
        $this->assertOpenApi($this->postJson($this->base.'/'.$folderId.'/restore'), 'POST', self::DOCUMENT.'/restore', 200)
            ->assertJsonPath('deleted_at', null);
        $this->assertOpenApi($this->getJson($url), 'GET', self::DOCUMENT, 200)->assertJsonPath('parent_id', $folderId);
    }

    public function test_list_and_search_page_only_readable_rows(): void
    {
        $author = User::factory()->create();
        $reader = User::factory()->create();
        $this->actingAs($author);
        $visible = [$this->createDocument(['title' => 'Planning Alpha'])->json('id'), $this->createDocument(['title' => 'Planning Bravo'])->json('id')];
        $this->createDocument(['title' => 'Planning Private', 'editor_ids' => [$author->id]]);
        $this->actingAs($reader);
        $this->mock(DocumentIndexingService::class)->shouldReceive('search')->andReturn(collect());

        foreach ([
            [$this->base.'?limit=1', self::COLLECTION],
            [$this->base.'/search?query=Planning&limit=1', self::COLLECTION.'/search'],
        ] as [$url, $path]) {
            $firstPage = $this->assertOpenApi($this->getJson($url), 'GET', $path, 200)
                ->assertJsonCount(1, 'data')->assertJsonPath('meta.has_more', true);
            $secondPage = $this->assertOpenApi($this->getJson($url.'&cursor='.$firstPage->json('meta.next_cursor')), 'GET', $path, 200)
                ->assertJsonCount(1, 'data')->assertJsonPath('meta.has_more', false);
            $this->assertOpenApi($this->getJson($url.'&cursor='.$secondPage->json('meta.prev_cursor')), 'GET', $path, 200)
                ->assertJsonPath('data.0.id', $firstPage->json('data.0.id'));
            $this->assertEqualsCanonicalizing($visible, [$firstPage->json('data.0.id'), $secondPage->json('data.0.id')]);
            $this->assertOpenApi($this->getJson($url.'&cursor=invalid'), 'GET', $path, 422)->assertJsonValidationErrors('cursor');
        }
        $this->assertOpenApi($this->getJson($this->base.'/search?query=s'), 'GET', self::COLLECTION.'/search', 422)
            ->assertJsonValidationErrors('query');
    }

    public function test_content_preconditions_and_version_history_preserve_html(): void
    {
        $this->actingAs(User::factory()->create());
        $created = $this->createDocument(['title' => 'Draft', 'content' => '<p>Old</p>', 'content_format' => 'html']);
        $url = $this->base.'/'.$created->json('id');
        $original = $created->headers->get('ETag');

        $this->assertOpenApi($this->patchJson($url, ['content' => 'Blind']), 'PATCH', self::DOCUMENT, 428)
            ->assertJsonPath('code', 'precondition_required')->assertJsonPath('document.content', '<p>Old</p>');
        $this->assertOpenApi($this->patchJson($url, ['content' => 'Weak'], ['If-Match' => 'W/'.$original]), 'PATCH', self::DOCUMENT, 422)
            ->assertJsonValidationErrors('if_match');
        $saved = $this->assertOpenApi(
            $this->patchJson($url, ['content' => 'New', 'content_format' => 'markdown', 'save_version' => true], ['If-Match' => $original]),
            'PATCH', self::DOCUMENT, 200,
        )->assertJsonPath('content', 'New');
        self::assertNotSame($original, $saved->headers->get('ETag'));
        $this->assertOpenApi(
            $this->patchJson($url, ['content' => 'Stale', 'save_version' => true], ['If-Match' => $original]),
            'PATCH', self::DOCUMENT, 412,
        )->assertJsonPath('code', 'precondition_failed')->assertJsonPath('document.content', 'New');

        $first = $this->assertOpenApi($this->getJson($url.'/versions'), 'GET', self::VERSIONS, 200)
            ->assertJsonCount(1, 'data')->assertJsonPath('data.0.content_format', 'html')->json('data.0.id');
        $this->assertOpenApi($this->getJson($url.'/versions/'.$first), 'GET', self::VERSIONS.'/{version}', 200)
            ->assertJsonPath('content', '<p>Old</p>');
        $restoreUrl = $url.'/versions/'.$first.'/restore';
        $restorePath = self::VERSIONS.'/{version}/restore';
        $this->assertOpenApi($this->postJson($restoreUrl), 'POST', $restorePath, 428);
        $this->assertOpenApi($this->postJson($restoreUrl, [], ['If-Match' => $original]), 'POST', $restorePath, 412);
        $this->assertOpenApi($this->postJson($restoreUrl, [], ['If-Match' => $saved->headers->get('ETag')]), 'POST', $restorePath, 200)
            ->assertJsonPath('content', '<p>Old</p>')->assertJsonPath('content_format', 'html');

        $next = $this->assertOpenApi($this->getJson($url.'/versions?limit=1'), 'GET', self::VERSIONS, 200)
            ->assertJsonPath('data.0.content', 'New')->json('meta.next_cursor');
        $this->assertOpenApi($this->getJson($url.'/versions?limit=1&cursor='.$next), 'GET', self::VERSIONS, 200)
            ->assertJsonPath('data.0.id', $first);
    }

    public function test_comments_scope_replies_and_allow_resolution_and_removal(): void
    {
        $this->actingAs(User::factory()->create());
        $id = $this->createDocument(['title' => 'Thread'])->json('id');
        $url = $this->base.'/'.$id.'/comments';
        $this->assertOpenApi($this->postJson($url, ['content' => '']), 'POST', self::COMMENTS, 422);
        $parent = $this->assertOpenApi($this->postJson($url, ['content' => 'A note']), 'POST', self::COMMENTS, 201)
            ->assertJsonPath('resolved', false)->json('id');
        $other = $this->createDocument(['title' => 'Other thread'])->json('id');
        $this->assertOpenApi($this->postJson($this->base.'/'.$other.'/comments', ['content' => 'Foreign reply', 'parent_id' => $parent]), 'POST', self::COMMENTS, 404);
        $reply = $this->assertOpenApi($this->postJson($url, ['content' => 'Reply', 'parent_id' => $parent]), 'POST', self::COMMENTS, 201)
            ->assertJsonPath('parent_id', $parent)->json('id');

        $page = $this->assertOpenApi($this->getJson($url.'?limit=1'), 'GET', self::COMMENTS, 200)->assertJsonCount(1, 'data');
        $this->assertOpenApi($this->getJson($url.'?limit=1&cursor='.$page->json('meta.next_cursor')), 'GET', self::COMMENTS, 200)
            ->assertJsonPath('meta.has_more', false);
        $this->assertOpenApi($this->patchJson($url.'/'.$parent), 'PATCH', self::COMMENTS.'/{comment}', 422);
        $this->assertOpenApi($this->patchJson($url.'/'.$parent, ['resolved' => true]), 'PATCH', self::COMMENTS.'/{comment}', 200)
            ->assertJsonPath('resolved', true);
        $this->assertOpenApi($this->patchJson($url.'/'.$parent, ['resolved' => false]), 'PATCH', self::COMMENTS.'/{comment}', 200)
            ->assertJsonPath('resolved_at', null)->assertJsonPath('resolved_by', null);
        $this->assertOpenApi($this->deleteJson($url.'/'.$reply), 'DELETE', self::COMMENTS.'/{comment}', 204);
    }

    public function test_attachments_support_cookie_and_signed_download_then_deletion(): void
    {
        Storage::fake('public');
        $owner = User::factory()->create();
        $this->actingAs($owner);
        $id = $this->createDocument(['title' => 'With attachments'])->json('id');
        $url = $this->base.'/'.$id.'/attachments';

        $this->assertOpenApi($this->postJson($url, []), 'POST', self::ATTACHMENTS, 422)->assertJsonValidationErrors('file');
        $upload = fn (string $name) => $this->assertOpenApi(
            $this->post($url, ['file' => UploadedFile::fake()->createWithContent($name, 'fixture')], ['Accept' => 'application/json']),
            'POST', self::ATTACHMENTS, 201,
        );
        $first = $upload('notes.txt')->assertJsonPath('name', 'notes.txt')->assertJsonPath('size_bytes', 7);
        $upload('other.txt');
        $page = $this->assertOpenApi($this->getJson($url.'?limit=1'), 'GET', self::ATTACHMENTS, 200)->assertJsonCount(1, 'data');
        $this->assertOpenApi($this->getJson($url.'?limit=1&cursor='.$page->json('meta.next_cursor')), 'GET', self::ATTACHMENTS, 200)
            ->assertJsonPath('meta.has_more', false);
        $file = $url.'/'.$first->json('id');
        $this->assertOpenApi($this->getJson($file), 'GET', self::ATTACHMENTS.'/{attachment}', 200)->assertJsonPath('name', 'notes.txt');

        // AssertsOpenApi validates exact media types. Arbitrary binary types
        // use the OpenAPI wildcard and are verified here with their wire headers.
        $this->assertAttachmentDownload($this->get($first->json('download_url')), 'fixture');
        $grant = $this->assertOpenApi($this->postJson($file.'/download-url'), 'POST', self::ATTACHMENTS.'/{attachment}/download-url', 200)->json('url');
        auth()->forgetGuards();
        $this->assertAttachmentDownload($this->get($grant), 'fixture');
        $this->assertOpenApi($this->get($grant.'&tamper=yes'), 'GET', '/document-attachment-downloads/{workspace}/{document}/{attachment}', 403);
        $this->travel(6)->minutes();
        $this->assertOpenApi($this->get($grant), 'GET', '/document-attachment-downloads/{workspace}/{document}/{attachment}', 403);
        $this->actingAs($owner);
        $this->assertOpenApi($this->deleteJson($file), 'DELETE', self::ATTACHMENTS.'/{attachment}', 204);
        $this->assertOpenApi($this->get($first->json('download_url')), 'GET', self::ATTACHMENTS.'/{attachment}/download', 404);
    }

    public function test_authentication_scope_and_workspace_write_guard_cover_every_route(): void
    {
        $this->assertOpenApi($this->get($this->base), 'GET', self::COLLECTION, 401)->assertJsonPath('code', 'unauthenticated');
        $actor = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $actor->id, 'role' => 'viewer']);
        $this->actingAs($actor);
        $foreign = Workspace::create(['name' => 'Private', 'slug' => 'private']);
        $this->assertOpenApi($this->getJson('/api/v1/workspaces/'.$foreign->id.'/documents'), 'GET', self::COLLECTION, 404);
        $foreignDoc = Document::factory()->create(['workspace_id' => $foreign->id, 'author_id' => $actor->id]);
        $this->assertOpenApi($this->getJson($this->base.'/'.$foreignDoc->id), 'GET', self::DOCUMENT, 404);

        foreach ($this->openApi()->paths as $path => $operations) {
            if (! str_starts_with($path, self::COLLECTION)) {
                continue;
            }

            $url = '/api/v1'.strtr($path, [
                '{workspace}' => $this->workspace->id,
                '{document}' => 'missing',
                '{attachment}' => 'missing',
                '{comment}' => 'missing',
                '{version}' => 'missing',
            ]);
            foreach ($operations as $method => $operation) {
                if (in_array($method, ['post', 'patch', 'delete'], true)) {
                    $this->assertOpenApi($this->json($method, $url), $method, $path, 403)
                        ->assertJsonPath('code', 'role_read_only');
                }
            }
        }
        $this->assertOpenApi($this->getJson($this->base), 'GET', self::COLLECTION, 200);
    }

    public function test_document_shares_govern_subresources_and_recursive_trash(): void
    {
        $owner = User::factory()->create();
        $editor = User::factory()->create();
        $viewer = User::factory()->create();
        $this->actingAs($editor);
        $this->actingAs($viewer);
        $this->actingAs($owner);

        $folder = $this->createDocument(['title' => 'Private folder', 'is_folder' => true, 'editor_ids' => [$editor->id], 'viewer_ids' => [$viewer->id]])->json('id');
        $child = $this->createDocument(['title' => 'Protected child', 'parent_id' => $folder, 'viewer_ids' => [$viewer->id]])->json('id');
        $url = $this->base.'/'.$child;

        $this->actingAs($viewer);
        $this->assertOpenApi($this->getJson($url), 'GET', self::DOCUMENT, 200);
        $this->assertOpenApi($this->patchJson($url, ['title' => 'Denied']), 'PATCH', self::DOCUMENT, 403)
            ->assertJsonPath('code', 'document_editor_required');

        $this->actingAs($editor);
        foreach (['/comments', '/versions', '/attachments', ''] as $suffix) {
            $this->assertOpenApi($this->getJson($url.$suffix), 'GET', self::DOCUMENT.$suffix, 404)->assertJsonPath('code', 'not_found');
        }
        $this->assertOpenApi($this->deleteJson($this->base.'/'.$folder), 'DELETE', self::DOCUMENT, 403);
        $this->assertDatabaseHas('documents', ['id' => $folder, 'deleted_at' => null]);

        DocumentPermission::where('document_id', $child)->delete();
        $this->assertOpenApi($this->deleteJson($this->base.'/'.$folder), 'DELETE', self::DOCUMENT, 204);
    }

    /** @param array<string, mixed> $data */
    private function createDocument(array $data): TestResponse
    {
        return $this->assertOpenApi($this->postJson($this->base, $data), 'POST', self::COLLECTION, 201);
    }

    private function assertAttachmentDownload(TestResponse $response, string $bytes): void
    {
        $response->assertOk()->assertHeader('Content-Type', 'text/plain')->assertHeader('X-Content-Type-Options', 'nosniff')
            ->assertDownload('notes.txt')->assertStreamedContent($bytes);
    }
}
