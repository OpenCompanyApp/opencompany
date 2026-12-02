<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Vfs\Core\VfsError;
use App\Domain\Vfs\OpenCompany\OpenCompanyVfs;
use App\Models\AgentPermission;
use App\Models\Document;
use App\Models\DocumentChunk;
use App\Models\DocumentPermission;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use App\Services\Memory\DocumentIndexingService;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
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
        $this->assertOpenApi($this->patchJson($url, ['parent_id' => $folderId, 'title' => 'Roadmap', 'icon' => 'ph:star']), 'PATCH', self::DOCUMENT, 200)
            ->assertJsonPath('parent_id', $folderId)->assertJsonPath('title', 'Roadmap')->assertJsonPath('icon', 'ph:star');
        $this->assertDatabaseHas('documents', ['id' => $id, 'title' => 'Roadmap', 'icon' => 'ph:star']);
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
        $this->assertOpenApi($this->deleteJson($url), 'DELETE', self::DOCUMENT, 204);
        $this->assertOpenApi($this->getJson($this->base.'?state=trashed&parent_id='.$folderId), 'GET', self::COLLECTION, 200)
            ->assertJsonCount(1, 'data')->assertJsonPath('data.0.id', $id);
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

    public function test_document_search_keeps_unindexed_text_matches_alongside_ranked_hits(): void
    {
        $author = User::factory()->create();
        $reader = User::factory()->create();
        $this->actingAs($author);
        $literal = $this->createDocument(['title' => 'Draft', 'content' => 'Notes about the lighthouse.'])->json('id');
        $ranked = $this->createDocument(['title' => 'Harbor navigation'])->json('id');
        $this->createDocument(['title' => 'Private lighthouse', 'editor_ids' => [$author->id]]);

        // A live index can rank related records before the exact match has
        // been indexed. Keep both sources and collapse overlapping hits.
        $index = $this->mock(DocumentIndexingService::class);
        $index->shouldReceive('search')->andReturn(
            collect([(new DocumentChunk(['document_id' => $ranked]))->forceFill(['similarity' => 0.9])]),
            collect([
                (new DocumentChunk(['document_id' => $ranked]))->forceFill(['similarity' => 0.9]),
                (new DocumentChunk(['document_id' => $literal]))->forceFill(['similarity' => 0.8]),
            ]),
        );
        $this->actingAs($reader);
        $url = $this->base.'/search?query=lighthouse';
        foreach (range(1, 2) as $_) {
            $this->assertOpenApi($this->getJson($url), 'GET', self::COLLECTION.'/search', 200)
                ->assertJsonCount(2, 'data')
                ->assertJsonPath('data.0.id', $literal)
                ->assertJsonPath('data.1.id', $ranked);
        }
    }

    public function test_content_preconditions_and_version_history_preserve_html(): void
    {
        $this->actingAs(User::factory()->create());
        $created = $this->createDocument(['title' => 'Draft', 'content' => '<p>Old</p>', 'content_format' => 'html']);
        $url = $this->base.'/'.$created->json('id');
        $id = $created->json('id');
        $original = $created->headers->get('ETag');
        $version = $created->json('version');
        $this->assertSame(Document::findOrFail($id)->contentVersion(), $version);
        $this->assertOpenApi($this->getJson($url), 'GET', self::DOCUMENT, 200)
            ->assertHeader('ETag', $original)->assertJsonPath('version', $version);

        $this->assertOpenApi($this->patchJson($url, ['content' => 'Blind']), 'PATCH', self::DOCUMENT, 428)
            ->assertJsonPath('code', 'precondition_required')->assertHeader('ETag', $original)->assertJsonMissingPath('document');
        $this->assertSame('<p>Old</p>', Document::findOrFail($id)->content);
        $this->assertOpenApi($this->patchJson($url, ['content' => 'Weak'], ['If-Match' => 'W/'.$original]), 'PATCH', self::DOCUMENT, 422)
            ->assertJsonValidationErrors('if_match');
        $saved = $this->assertOpenApi(
            $this->patchJson($url, ['content' => 'New', 'content_format' => 'markdown', 'save_version' => true], ['If-Match' => $original, 'Idempotency-Key' => (string) Str::uuid()]),
            'PATCH', self::DOCUMENT, 200,
        )->assertJsonPath('content', 'New');
        self::assertNotSame($original, $saved->headers->get('ETag'));
        self::assertNotSame($version, $saved->json('version'));
        $this->assertSame('New', Document::findOrFail($id)->content);
        $this->assertOpenApi(
            $this->patchJson($url, ['content' => 'Stale', 'save_version' => true], ['If-Match' => $original, 'Idempotency-Key' => (string) Str::uuid()]),
            'PATCH', self::DOCUMENT, 412,
        )->assertJsonPath('code', 'precondition_failed')->assertHeader('ETag', $saved->headers->get('ETag'))->assertJsonMissingPath('document');

        $first = $this->assertOpenApi($this->getJson($url.'/versions'), 'GET', self::VERSIONS, 200)
            ->assertJsonCount(1, 'data')->assertJsonPath('data.0.content_format', 'html')->json('data.0.id');
        $this->assertOpenApi($this->getJson($url.'/versions/'.$first), 'GET', self::VERSIONS.'/{version}', 200)
            ->assertJsonPath('content', '<p>Old</p>');
        $restoreUrl = $url.'/versions/'.$first.'/restore';
        $restorePath = self::VERSIONS.'/{version}/restore';
        $this->assertOpenApi($this->postJson($restoreUrl, [], ['Idempotency-Key' => (string) Str::uuid()]), 'POST', $restorePath, 428);
        $this->assertOpenApi($this->postJson($restoreUrl, [], ['If-Match' => $original, 'Idempotency-Key' => (string) Str::uuid()]), 'POST', $restorePath, 412);
        $this->assertOpenApi($this->postJson($restoreUrl, [], ['If-Match' => $saved->headers->get('ETag'), 'Idempotency-Key' => (string) Str::uuid()]), 'POST', $restorePath, 200)
            ->assertJsonPath('content', '<p>Old</p>')->assertJsonPath('content_format', 'html');

        $next = $this->assertOpenApi($this->getJson($url.'/versions?limit=1'), 'GET', self::VERSIONS, 200)
            ->assertJsonPath('data.0.content', 'New')->json('meta.next_cursor');
        $this->assertOpenApi($this->getJson($url.'/versions?limit=1&cursor='.$next), 'GET', self::VERSIONS, 200)
            ->assertJsonPath('data.0.id', $first);
    }

    public function test_snapshot_only_patch_replays_the_etag_and_writes_one_version(): void
    {
        $this->actingAs(User::factory()->create());
        $created = $this->createDocument(['title' => 'History', 'content' => 'Existing content']);
        $url = $this->base.'/'.$created->json('id');
        $headers = ['Idempotency-Key' => 'snapshot-only', 'If-Match' => $created->headers->get('ETag')];
        $payload = ['save_version' => true];

        $this->patchJson($url, $payload)->assertUnprocessable()->assertJsonValidationErrors('idempotency_key');
        $saved = $this->patchJson($url, $payload, $headers)->assertOk();
        $this->patchJson($url, $payload, $headers)->assertOk()
            ->assertHeader('ETag', $saved->headers->get('ETag'))->assertExactJson($saved->json());
        $this->patchJson($url, $payload + ['change_description' => 'Different intent'], $headers)->assertConflict();
        $this->getJson($url.'/versions')->assertOk()->assertJsonCount(1, 'data');
    }

    public function test_same_second_document_edits_advance_the_shared_api_and_vfs_revision(): void
    {
        $this->freezeSecond();
        $this->actingAs(User::factory()->create());
        $agent = User::factory()->agent()->create();
        $folder = $this->createDocument(['title' => 'Plans', 'is_folder' => true])->json('id');
        AgentPermission::create([
            'id' => (string) Str::uuid(),
            'agent_id' => $agent->id, 'scope_type' => 'folder', 'scope_key' => $folder,
            'permission' => 'allow', 'requires_approval' => false,
        ]);
        $created = $this->createDocument(['title' => 'Plan', 'content' => 'Same text', 'parent_id' => $folder]);
        $id = $created->json('id');
        $url = $this->base.'/'.$id;
        $vfs = app(OpenCompanyVfs::class);
        $path = '/docs/by-id/'.$id;
        $this->assertSame($created->json('version'), $vfs->readContentWithVersion($agent, $path)['version']);

        // A format-only edit and a title-only edit both used to leave the tag
        // unchanged if the content and second-resolution timestamp matched.
        $current = $created;
        foreach ([
            [['content_format' => 'html'], ['content_format' => 'markdown']],
            [['title' => 'First rename'], ['title' => 'Stale rename']],
        ] as [$change, $staleChange]) {
            $original = $current->headers->get('ETag');
            $current = $this->assertOpenApi(
                $this->patchJson($url, $change, ['If-Match' => $original]), 'PATCH', self::DOCUMENT, 200,
            );
            $this->assertSame($created->json('updated_at'), $current->json('updated_at'));
            $this->assertNotSame($original, $current->headers->get('ETag'));
            $this->assertOpenApi(
                $this->patchJson($url, $staleChange, ['If-Match' => $original]), 'PATCH', self::DOCUMENT, 412,
            )->assertHeader('ETag', $current->headers->get('ETag'))->assertJsonMissingPath('document');
            $this->assertOpenApi($this->getJson($url), 'GET', self::DOCUMENT, 200)
                ->assertJsonPath('version', $current->json('version'));
        }

        try {
            $vfs->write($agent, $path, 'Stale VFS edit', 'overwrite', $created->json('version'));
            $this->fail('A VFS overwrite accepted the revision from before the API edits.');
        } catch (VfsError $error) {
            $this->assertSame('conflict', $error->errorCode);
        }
        $revision = $vfs->readContentWithVersion($agent, $path)['version'];
        $this->assertSame($current->json('version'), $revision);
        $saved = $vfs->write($agent, $path, 'Agent edit', 'overwrite', $revision);
        $this->assertOpenApi(
            $this->patchJson($url, ['content' => 'Stale API edit'], ['If-Match' => $current->headers->get('ETag')]),
            'PATCH', self::DOCUMENT, 412,
        )->assertJsonPath('code', 'precondition_failed')->assertJsonMissingPath('document');
        $this->assertOpenApi($this->getJson($url), 'GET', self::DOCUMENT, 200)
            ->assertJsonPath('version', $saved['version'])->assertJsonPath('content', 'Agent edit');
        $this->assertSame('Agent edit', Document::findOrFail($id)->content);

        $foreign = Workspace::create(['name' => 'Foreign Docs', 'slug' => 'foreign-docs']);
        $outside = Document::factory()->create(['workspace_id' => $foreign->id]);
        $this->assertOpenApi(
            $this->patchJson($this->base.'/'.$outside->id, ['content_format' => 'html'], ['If-Match' => '"'.$outside->contentVersion().'"']),
            'PATCH', self::DOCUMENT, 404,
        )->assertJsonPath('code', 'not_found');
    }

    public function test_comments_scope_replies_and_allow_resolution_and_removal(): void
    {
        $this->actingAs(User::factory()->create());
        $id = $this->createDocument(['title' => 'Thread'])->json('id');
        $url = $this->base.'/'.$id.'/comments';
        $this->assertOpenApi($this->postJson($url, ['content' => '']), 'POST', self::COMMENTS, 422);
        $parent = $this->assertOpenApi($this->postJson($url, ['content' => 'A note'], ['Idempotency-Key' => (string) Str::uuid()]), 'POST', self::COMMENTS, 201)
            ->assertJsonPath('resolved', false)->json('id');
        $other = $this->createDocument(['title' => 'Other thread'])->json('id');
        $this->assertOpenApi($this->postJson($this->base.'/'.$other.'/comments', ['content' => 'Foreign reply', 'parent_id' => $parent]), 'POST', self::COMMENTS, 404);
        $reply = $this->assertOpenApi($this->postJson($url, ['content' => 'Reply', 'parent_id' => $parent], ['Idempotency-Key' => (string) Str::uuid()]), 'POST', self::COMMENTS, 201)
            ->assertJsonPath('parent_id', $parent)->json('id');

        $page = $this->assertOpenApi($this->getJson($url.'?limit=1'), 'GET', self::COMMENTS, 200)->assertJsonCount(1, 'data');
        $this->assertOpenApi($this->getJson($url.'?limit=1&cursor='.$page->json('meta.next_cursor')), 'GET', self::COMMENTS, 200)
            ->assertJsonPath('meta.has_more', false);
        $this->assertOpenApi($this->getJson($url.'/'.$reply), 'GET', self::COMMENTS.'/{comment}', 200)
            ->assertJsonPath('parent_id', $parent);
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
        Storage::fake('attachments');
        $owner = User::factory()->create();
        $this->actingAs($owner);
        $id = $this->createDocument(['title' => 'With attachments'])->json('id');
        $url = $this->base.'/'.$id.'/attachments';

        $this->assertOpenApi($this->postJson($url, []), 'POST', self::ATTACHMENTS, 422)->assertJsonValidationErrors('file');
        $upload = fn (string $name) => $this->assertOpenApi(
            $this->post($url, ['file' => UploadedFile::fake()->createWithContent($name, 'fixture')], ['Accept' => 'application/json', 'Idempotency-Key' => (string) Str::uuid()]),
            'POST', self::ATTACHMENTS, 201,
        );
        $first = $upload('notes.txt')->assertJsonPath('name', 'notes.txt')->assertJsonPath('size_bytes', 7);
        $upload('other.txt');
        $key = \App\Models\DocumentAttachment::findOrFail($first->json('id'))->url;
        Storage::disk('attachments')->assertExists($key);
        Storage::disk('public')->assertMissing($key);
        $page = $this->assertOpenApi($this->getJson($url.'?limit=1'), 'GET', self::ATTACHMENTS, 200)->assertJsonCount(1, 'data');
        $this->assertOpenApi($this->getJson($url.'?limit=1&cursor='.$page->json('meta.next_cursor')), 'GET', self::ATTACHMENTS, 200)
            ->assertJsonPath('meta.has_more', false);
        $file = $url.'/'.$first->json('id');
        $this->assertOpenApi($this->getJson($file), 'GET', self::ATTACHMENTS.'/{attachment}', 200)->assertJsonPath('name', 'notes.txt');

        // AssertsOpenApi validates exact media types. Arbitrary binary types
        // use the OpenAPI wildcard and are verified here with their wire headers.
        $this->assertAttachmentDownload($this->get($first->json('download_url')), self::ATTACHMENTS.'/{attachment}/download', 'fixture');
        $grant = $this->assertOpenApi($this->postJson($file.'/download-url'), 'POST', self::ATTACHMENTS.'/{attachment}/download-url', 200)->json('url');
        auth()->forgetGuards();
        $this->assertAttachmentDownload($this->get($grant), '/document-attachment-downloads/{workspace}/{document}/{attachment}', 'fixture');
        $this->assertOpenApi($this->get($grant.'&tamper=yes'), 'GET', '/document-attachment-downloads/{workspace}/{document}/{attachment}', 403);
        $this->actingAs($owner);
        $this->assertOpenApi($this->deleteJson($this->base.'/'.$id), 'DELETE', self::DOCUMENT, 204);
        $this->assertOpenApi($this->get($grant), 'GET', '/document-attachment-downloads/{workspace}/{document}/{attachment}', 404);
        \App\Models\Document::withTrashed()->findOrFail($id)->restore();
        $this->travel(6)->minutes();
        $this->assertOpenApi($this->get($grant), 'GET', '/document-attachment-downloads/{workspace}/{document}/{attachment}', 403);
        $this->actingAs($owner);
        $this->assertOpenApi($this->deleteJson($file), 'DELETE', self::ATTACHMENTS.'/{attachment}', 204);
        $this->assertOpenApi($this->get($first->json('download_url')), 'GET', self::ATTACHMENTS.'/{attachment}/download', 404);
    }

    public function test_authentication_scope_and_workspace_write_guard_cover_every_route(): void
    {
        $actor = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $actor->id, 'role' => 'viewer']);
        $foreign = Workspace::create(['name' => 'Private', 'slug' => 'private']);
        $foreignDoc = Document::factory()->create(['workspace_id' => $foreign->id, 'author_id' => $actor->id]);
        $operations = $this->workspaceOperations();

        foreach ($operations as [$method, $path]) {
            $url = $this->operationUrl($path, $this->workspace->id, $foreignDoc->id);
            $this->assertOpenApi($this->json($method, $url), $method, $path, 401)->assertJsonPath('code', 'unauthenticated');
        }

        $this->actingAs($actor);
        foreach ($operations as [$method, $path]) {
            $foreignUrl = $this->operationUrl($path, $foreign->id, $foreignDoc->id);
            $this->assertOpenApi($this->json($method, $foreignUrl), $method, $path, 404)->assertJsonPath('code', 'not_found');
            $localUrl = $this->operationUrl($path, $this->workspace->id, $foreignDoc->id);
            if ($method !== 'get' && ! str_ends_with($path, '/download-url')) {
                $this->assertOpenApi($this->json($method, $localUrl), $method, $path, 403)->assertJsonPath('code', 'role_read_only');
            } elseif (str_contains($path, '{document}')) {
                $this->assertOpenApi($this->json($method, $localUrl), $method, $path, 404)->assertJsonPath('code', 'not_found');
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
        $foreignActor = User::factory()->create();
        $this->assertOpenApi(
            $this->postJson($this->base, ['title' => 'Foreign share', 'viewer_ids' => [$foreignActor->id]]),
            'POST', self::COLLECTION, 404,
        );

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
        $this->assertOpenApi($this->deleteJson($this->base.'/'.$folder), 'DELETE', self::DOCUMENT, 404);
        $this->assertDatabaseHas('documents', ['id' => $folder, 'deleted_at' => null]);
        $this->assertDatabaseHas('authorization_ledger_entries', [
            'workspace_id' => $this->workspace->id,
            'resource_id' => $child,
            'action' => 'document.delete',
            'effect' => 'deny',
            'reason_code' => 'document_not_shared',
        ]);

        DocumentPermission::where('document_id', $child)->delete();
        $this->assertOpenApi($this->deleteJson($this->base.'/'.$folder), 'DELETE', self::DOCUMENT, 204);
    }

    /** @return list<array{string, string}> */
    private function workspaceOperations(): array
    {
        $operations = [];
        foreach ($this->openApi()->paths as $path => $pathItem) {
            if (! str_starts_with($path, self::COLLECTION)) {
                continue;
            }

            foreach ($pathItem as $method => $definition) {
                if (in_array($method, ['get', 'post', 'patch', 'delete'], true)) {
                    $operations[] = [$method, $path];
                }
            }
        }

        return $operations;
    }

    private function operationUrl(string $path, string $workspace, string $document): string
    {
        return '/api/v1'.strtr($path, [
            '{workspace}' => $workspace,
            '{document}' => $document,
            '{attachment}' => 'missing',
            '{comment}' => 'missing',
            '{version}' => 'missing',
        ]);
    }

    /** @param array<string, mixed> $data */
    private function createDocument(array $data): TestResponse
    {
        return $this->assertOpenApi($this->postJson($this->base, $data, ['Idempotency-Key' => (string) Str::uuid()]), 'POST', self::COLLECTION, 201);
    }

    private function assertAttachmentDownload(TestResponse $response, string $path, string $bytes): void
    {
        $schema = $this->resolveOpenApiRef($this->openApi()->paths->{$path}->get->responses->{'200'});
        self::assertSame('binary', $schema->content->{'*/*'}->schema->format);
        foreach (array_keys((array) $schema->headers) as $header) {
            $response->assertHeader($header);
        }

        $mimeType = explode(';', (string) $response->headers->get('Content-Type'), 2)[0];
        self::assertSame('text/plain', $mimeType);
        $response->assertOk()->assertHeader('X-Content-Type-Options', 'nosniff')
            ->assertDownload('notes.txt')->assertStreamedContent($bytes);
    }
}
