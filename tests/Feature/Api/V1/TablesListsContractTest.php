<?php

namespace Tests\Feature\Api\V1;

use App\Models\Channel;
use App\Models\DataTable;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\UploadedFile;
use Illuminate\Routing\Middleware\ThrottleRequests;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises workspace-table and list operations through the published HTTP contract. */
final class TablesListsContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PREFIX = '/workspaces/{workspace}';

    protected function setUp(): void
    {
        parent::setUp();
        config(['sanctum.stateful' => ['localhost']]);
        $this->withHeader('Origin', 'http://localhost');
    }

    public function test_table_schema_rows_paging_and_duplication(): void
    {
        $actor = User::factory()->create();
        $this->actingAs($actor);
        $table = $this->operation('POST', '/tables', 201, body: ['name' => 'Inventory', 'columns' => [['name' => 'Asset']]])->json('id');
        $params = ['table' => $table];
        $this->operation('GET', '/tables', 200)->assertJsonPath('data.0.created_by', $actor->id);
        $this->operation('GET', '/tables/{table}', 200, $params)->assertJsonPath('name', 'Inventory');
        $this->operation('PATCH', '/tables/{table}', 200, $params, ['description' => 'On hand'])->assertJsonPath('description', 'On hand');

        $column = $this->operation('GET', '/tables/{table}/columns', 200, $params)->json('data.0.id');
        $extra = $this->operation('POST', '/tables/{table}/columns', 201, $params, ['name' => 'Quantity', 'type' => 'number'])->json('id');
        $this->operation('PUT', '/tables/{table}/columns/order', 204, $params, ['positions' => [['id' => $extra, 'position' => 0], ['id' => $column, 'position' => 1]]]);
        $this->operation('GET', '/tables/{table}/columns/{column}', 200, $params + ['column' => $column])->assertJsonPath('order', 1);
        $this->operation('PATCH', '/tables/{table}/columns/{column}', 200, $params + ['column' => $extra], ['required' => true])->assertJsonPath('required', true);
        $this->operation('DELETE', '/tables/{table}/columns/{column}', 204, $params + ['column' => $extra]);

        $view = $this->operation('POST', '/tables/{table}/views', 201, $params, ['name' => 'Cards', 'type' => 'gallery', 'config' => ['title_column_id' => $column]])->json('id');
        $this->operation('GET', '/tables/{table}/views/{view}', 200, $params + ['view' => $view])->assertJsonPath('config.title_column_id', $column);
        $this->operation('PATCH', '/tables/{table}/views/{view}', 200, $params + ['view' => $view], ['name' => 'Assets'])->assertJsonPath('name', 'Assets');

        $this->operation('POST', '/tables/{table}/rows', 422, $params, ['data' => ['unnamed cell']])->assertJsonValidationErrors('data');
        $row = $this->operation('POST', '/tables/{table}/rows', 201, $params, ['data' => [$column => 'Laptop']])->json('id');
        $batch = $this->operation('POST', '/tables/{table}/rows/bulk-create', 201, $params, ['rows' => [['data' => [$column => 'Charger']]]])->json('rows.0.id');
        $this->operation('GET', '/tables/stats', 200)->assertJsonPath('data.0.row_count', 2)->assertJsonPath('data.0.column_count', 1);
        $path = '/tables/{table}/rows';
        $first = $this->operation('GET', $path, 200, $params, query: ['limit' => 1])->assertJsonPath('meta.has_more', true);
        $second = $this->operation('GET', $path, 200, $params, query: ['limit' => 1, 'cursor' => $first->json('meta.next_cursor')])->assertJsonPath('meta.has_more', false);
        $this->assertEqualsCanonicalizing([$row, $batch], [$first->json('data.0.id'), $second->json('data.0.id')]);
        $this->operation('GET', $path, 200, $params, query: ['limit' => 1, 'cursor' => $second->json('meta.prev_cursor')])->assertExactJson($first->json());
        $this->operation('GET', $path, 422, $params, query: ['cursor' => 'bad'])->assertJsonValidationErrors('cursor');
        $this->operation('GET', $path, 200, $params, query: ['search' => 'CHARGE'])->assertJsonPath('data.0.id', $batch);

        $rowParams = $params + ['row' => $row];
        $this->operation('GET', '/tables/{table}/rows/{row}', 200, $rowParams)->assertJsonPath('data.'.$column, 'Laptop');
        $this->operation('PATCH', '/tables/{table}/rows/{row}', 200, $rowParams, ['data' => [$column => 'Monitor']])->assertJsonPath('data.'.$column, 'Monitor');
        $this->operation('POST', '/tables/{table}/rows/bulk-trash', 404, $params, ['row_ids' => [$row, Str::uuid()->toString()]]);
        $this->operation('GET', '/tables/{table}/rows/{row}', 200, $rowParams);
        $this->operation('POST', '/tables/{table}/rows/bulk-trash', 204, $params, ['row_ids' => [$batch]]);
        $this->operation('DELETE', '/tables/{table}/rows/{row}', 204, $rowParams);
        $this->operation('GET', $path, 200, $params, query: ['state' => 'trashed'])->assertJsonCount(2, 'data');
        $this->operation('POST', '/tables/{table}/rows/{row}/restore', 200, $rowParams)->assertJsonPath('deleted_at', null);

        // A copy must render with its own cell and view column IDs. The other row remains in source trash.
        $copy = $this->operation('POST', '/tables/{table}/duplicate', 201, $params)->json('id');
        $copiedColumn = $this->operation('GET', '/tables/{table}/columns', 200, ['table' => $copy])->json('data.0.id');
        $this->assertNotSame($column, $copiedColumn);
        $this->operation('GET', '/tables/{table}/views', 200, ['table' => $copy])->assertJsonPath('data.0.config.title_column_id', $copiedColumn);
        $this->operation('GET', $path, 200, ['table' => $copy])->assertJsonCount(1, 'data')->assertJsonPath('data.0.data.'.$copiedColumn, 'Monitor');
        $this->operation('GET', '/tables/{table}/rows/{row}', 404, ['table' => $copy, 'row' => $row]);
        $this->operation('DELETE', '/tables/{table}', 204, $params);
        $this->operation('GET', '/tables/{table}/rows', 404, $params);
        $this->operation('GET', '/tables/trash', 200)->assertJsonPath('data.0.id', $table);
        $this->operation('POST', '/tables/{table}/restore', 204, $params);
        $this->operation('GET', '/tables/{table}/columns', 200, $params)->assertJsonPath('data.0.id', $column);
        $this->operation('GET', '/tables/{table}/views/{view}', 200, $params + ['view' => $view])->assertJsonPath('name', 'Assets');
        $this->operation('GET', '/tables/{table}/rows', 200, $params)->assertJsonPath('data.0.id', $row);
        $this->operation('GET', '/tables/{table}/rows', 200, $params, query: ['state' => 'trashed'])->assertJsonPath('data.0.id', $batch);

        $this->operation('DELETE', '/tables/{table}', 204, $params);
        $this->workspace->update(['governance_preset' => 'team']);
        $this->operation('DELETE', '/tables/{table}/purge', 202, $params)->assertJsonPath('approval.type', 'purge');
        $this->assertDatabaseHas('data_table_rows', ['id' => $row]);

        $this->workspace->update(['governance_preset' => 'personal']);
        $this->operation('DELETE', '/tables/{table}/purge', 204, $params);
        $this->assertDatabaseMissing('data_tables', ['id' => $table]);
        $this->assertDatabaseMissing('data_table_rows', ['id' => $row]);
        $this->assertDatabaseMissing('data_table_columns', ['id' => $column]);
        $this->assertDatabaseMissing('data_table_views', ['id' => $view]);
    }

    public function test_retention_purges_only_expired_trash_in_an_allowing_workspace(): void
    {
        $actor = User::factory()->create();
        $this->actingAs($actor);
        $this->workspace->update(['governance_preset' => 'personal']);
        $team = Workspace::create(['name' => 'Team', 'slug' => 'team', 'governance_preset' => 'team']);

        $old = DataTable::create(['workspace_id' => $this->workspace->id, 'name' => 'Expired']);
        $recent = DataTable::create(['workspace_id' => $this->workspace->id, 'name' => 'Recent']);
        $held = DataTable::create(['workspace_id' => $team->id, 'name' => 'Held for approval']);
        foreach ([$old, $recent, $held] as $table) {
            $table->delete();
        }
        foreach ([$old, $held] as $table) {
            $table->forceFill(['deleted_at' => now()->subDays(30)])->save();
        }

        $this->artisan('trash:purge-expired')->assertSuccessful();
        $this->assertModelMissing($old);
        $this->assertSoftDeleted($recent);
        $this->assertSoftDeleted($held);
        $this->assertDatabaseHas('workspace_events', ['type' => 'table.purge', 'subject' => $old->id, 'actor_type' => 'system']);
        $this->operation('DELETE', '/tables/{table}/purge', 404, ['table' => $held->id]);
        $this->operation('POST', '/tables/{table}/restore', 404, ['table' => $held->id]);
    }

    public function test_import_is_atomic_and_exports_can_be_redeemed_with_or_without_a_session(): void
    {
        $actor = User::factory()->create();
        $this->actingAs($actor);
        $table = $this->operation('POST', '/tables', 201, body: ['name' => 'Inventory', 'columns' => [['name' => 'Asset']]])->json('id');
        $params = ['table' => $table];
        $column = $this->operation('GET', '/tables/{table}/columns', 200, $params)->json('data.0.id');

        $path = '/tables/{table}/import';
        $upload = fn (string $contents, string $format) => $this->post($this->url($path, $params), [
            'file' => UploadedFile::fake()->createWithContent('rows.'.$format, $contents),
            'format' => $format,
        ], ['Idempotency-Key' => (string) Str::uuid()]);
        $this->assertOpenApi($upload("Asset\nMonitor\n", 'csv'), 'POST', self::PREFIX.$path, 200)->assertJsonPath('imported_count', 1);
        $this->assertOpenApi($upload('[{"'.$column.'":"Charger"},"malformed row"]', 'json'), 'POST', self::PREFIX.$path, 422);
        $this->operation('GET', '/tables/{table}/rows', 200, $params)->assertJsonCount(1, 'data');

        $path = '/tables/{table}/export';
        $csv = $this->operation('GET', $path, 200, $params, query: ['format' => 'csv']);
        $csv->assertDownload('Inventory.csv');
        $this->assertSame("Asset\nMonitor\n", $csv->streamedContent());
        $link = $this->operation('POST', $path.'/download-url', 200, $params, ['format' => 'json'])->json('url');

        Auth::forgetGuards();
        $signed = $this->get($link)->assertOk()->assertDownload('Inventory.json');
        // The assertion helper consumes ordinary response bytes. Capture the
        // attachment stream once and retain the actual headers for validation.
        $captured = TestResponse::fromBaseResponse(response(
            $signed->streamedContent(), $signed->getStatusCode(), $signed->headers->all(),
        ));
        $this->assertOpenApi($captured, 'GET', self::PREFIX.$path.'/signed', 200)
            ->assertJsonPath('rows.0.data.'.$column, 'Monitor');
        $this->get($link.'&extra=tampered')->assertForbidden();
        $this->travel(6)->minutes();
        $this->get($link)->assertForbidden();
        $this->travelBack();
        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $actor->id)->delete();
        $this->get($link)->assertNotFound();
    }

    public function test_list_hierarchy_statuses_comments_and_templates(): void
    {
        $actor = User::factory()->create();
        $this->actingAs($actor);
        $statuses = $this->operation('GET', '/list-statuses', 200)->json('data');
        $default = collect($statuses)->firstWhere('is_default', true);
        if ($default === null) {
            $default = $this->operation('POST', '/list-statuses', 201, body: ['name' => 'Backlog', 'color' => 'neutral', 'icon' => 'ph:circle'])->json();
            $this->operation('PATCH', '/list-statuses/{status}', 200, ['status' => $default['id']], ['is_default' => true]);
        }
        $status = $this->operation('POST', '/list-statuses', 201, body: ['name' => 'Ready for review', 'color' => 'green', 'icon' => 'ph:check', 'is_done' => true])->json();
        $this->operation('PUT', '/list-statuses/order', 204, body: ['positions' => [['id' => $status['id'], 'position' => 10]]]);
        $this->operation('GET', '/list-statuses/{status}', 200, ['status' => $status['id']])->assertJsonPath('position', 10);

        $project = $this->operation('POST', '/list-items', 201, body: ['title' => 'Launch', 'is_folder' => true])->json('id');
        $this->operation('POST', '/list-items', 422, body: ['title' => 'Orphan'])->assertJsonValidationErrors('parent_id');
        $item = $this->operation('POST', '/list-items', 201, body: ['title' => 'Review copy', 'parent_id' => $project])->json('id');
        $params = ['item' => $item];
        $this->operation('PATCH', '/list-items/{item}', 422, ['item' => $project], ['parent_id' => $project])->assertJsonValidationErrors('parent_id');
        $this->operation('PATCH', '/list-items/{item}', 200, $params, ['assignee_id' => $actor->id])->assertJsonPath('assignee_id', $actor->id);
        $this->operation('PUT', '/list-items/order', 204, body: ['positions' => [['id' => $item, 'position' => 9, 'status' => $status['slug']]]]);
        $this->operation('GET', '/list-items/{item}', 200, $params)->assertJsonPath('position', 9)->assertJsonPath('status', $status['slug']);

        $comment = $this->operation('POST', '/list-items/{item}/comments', 201, $params, ['content' => 'Reviewed'])->json('id');
        $this->operation('POST', '/list-items/{item}/comments', 201, $params, ['content' => 'Thanks', 'parent_id' => $comment])->assertJsonPath('parent_id', $comment);
        $this->operation('GET', '/list-items/{item}/comments', 200, $params, query: ['limit' => 1])->assertJsonPath('meta.has_more', true);
        $this->operation('GET', '/list-items/{item}/comments/{comment}', 200, $params + ['comment' => $comment])->assertJsonPath('author_id', $actor->id);
        $this->operation('DELETE', '/list-items/{item}/comments/{comment}', 204, $params + ['comment' => $comment]);

        $template = $this->operation('POST', '/list-templates', 201, body: ['name' => 'Review', 'default_title' => 'Review copy'])->json('id');
        $this->operation('PATCH', '/list-templates/{template}', 200, ['template' => $template], ['default_priority' => 'high']);
        $this->operation('GET', '/list-templates', 200)->assertJsonPath('data.0.usage_count', 0);
        $this->operation('POST', '/list-templates/{template}/items', 201, ['template' => $template], ['parent_id' => $project])->assertJsonPath('priority', 'high');
        $this->operation('GET', '/list-templates/{template}', 200, ['template' => $template])->assertJsonPath('usage_count', 1);
        $this->operation('DELETE', '/list-templates/{template}', 204, ['template' => $template]);

        $this->operation('DELETE', '/list-items/{item}', 204, ['item' => $project]);
        $this->operation('GET', '/list-items', 200, query: ['state' => 'trashed'])->assertJsonCount(3, 'data');
        $this->operation('DELETE', '/list-statuses/{status}', 204, ['status' => $status['id']], query: ['replacement_status' => $default['slug']]);
        $this->operation('POST', '/list-items/{item}/restore', 200, ['item' => $project]);
        $this->operation('GET', '/list-items/{item}', 200, $params)->assertJsonPath('status', $default['slug'])->assertJsonPath('completed_at', null);
    }

    public function test_scopes_and_viewer_permissions_are_enforced_before_child_mutations(): void
    {
        $foreign = Workspace::create(['name' => 'Foreign workspace', 'slug' => 'foreign']);
        $foreignTable = DataTable::create(['workspace_id' => $foreign->id, 'name' => 'Foreign']);
        $this->operation('GET', '/tables', 401);
        $this->operation('POST', '/list-items', 401);
        $actor = User::factory()->create();
        $this->actingAs($actor);
        $this->operation('GET', '/tables', 404, ['workspace' => $foreign->id]);
        $this->operation('GET', '/tables/{table}/columns', 404, ['table' => $foreignTable->id]);
        $private = Channel::factory()->private()->create();
        $this->operation('GET', '/list-channels', 200)->assertJsonCount(0, 'data');
        $this->operation('GET', '/list-assignees', 200)->assertJsonPath('data.0.id', $actor->id);
        $this->operation('POST', '/list-items', 404, body: ['title' => 'Hidden', 'is_folder' => true, 'channel_id' => $private->id]);
        $this->operation('POST', '/tables', 422, body: ['columns' => [['type' => 'invalid']]])->assertJsonValidationErrors(['name', 'columns.0.name', 'columns.0.type']);

        $table = $this->operation('POST', '/tables', 201, body: ['name' => 'Viewer can read'])->json('id');
        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $actor->id)->update(['role' => 'viewer']);
        $this->operation('GET', '/tables/{table}', 200, ['table' => $table]);
        $this->operation('POST', '/tables/{table}/export/download-url', 200, ['table' => $table], ['format' => 'csv']);
        $this->operation('DELETE', '/tables/{table}', 403, ['table' => $table])->assertJsonPath('code', 'role_read_only');
        $this->operation('PUT', '/list-items/order', 403)->assertJsonPath('code', 'role_read_only');
    }

    public function test_all_area_operations_enforce_workspace_and_write_middleware(): void
    {
        $this->withoutMiddleware(ThrottleRequests::class);
        $params = array_fill_keys(['table', 'row', 'column', 'view', 'item', 'comment', 'status', 'template'], Str::uuid()->toString());
        $foreign = Workspace::create(['name' => 'Outside membership', 'slug' => 'outside-membership']);
        $operations = [];
        foreach ($this->openApi()->paths as $path => $methods) {
            if (! str_starts_with($path, self::PREFIX)) {
                continue;
            }
            foreach ($methods as $method => $operation) {
                if (array_intersect($operation->tags ?? [], ['Tables', 'Lists']) && ! isset($operation->security)) {
                    $operations[] = [strtoupper($method), substr($path, strlen(self::PREFIX))];
                }
            }
        }
        $this->assertNotEmpty($operations);

        // These requests deliberately contain no valid form data. Tenant and
        // write authorization must run before form validation or child lookup.
        foreach ($operations as [$method, $path]) {
            $this->operation($method, $path, 401, $params)->assertJsonPath('code', 'unauthenticated');
        }
        $actor = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $actor->id, 'role' => 'viewer']);
        $this->actingAs($actor);
        foreach ($operations as [$method, $path]) {
            $this->operation($method, $path, 404, $params + ['workspace' => $foreign->id])->assertJsonPath('code', 'not_found');
            if ($method !== 'GET' && ! str_ends_with($path, '/export/download-url')) {
                $this->operation($method, $path, 403, $params)->assertJsonPath('code', 'role_read_only');
            }
        }
    }

    public function test_area_forms_and_cursor_parameters_are_validated_before_resource_queries(): void
    {
        $this->actingAs(User::factory()->create());
        $params = array_fill_keys(['table', 'row', 'column', 'view', 'item', 'status', 'template'], Str::uuid()->toString());
        $invalidBodies = [
            ['POST', '/tables', ['name' => []], 'name'],
            ['PATCH', '/tables/{table}', ['icon' => []], 'icon'],
            ['POST', '/tables/{table}/columns', ['name' => 'Column', 'type' => 'invalid'], 'type'],
            ['PATCH', '/tables/{table}/columns/{column}', ['order' => -1], 'order'],
            ['PUT', '/tables/{table}/columns/order', ['positions' => [['id' => 'invalid', 'position' => 0]]], 'positions.0.id'],
            ['POST', '/tables/{table}/rows', ['data' => 'invalid'], 'data'],
            ['PATCH', '/tables/{table}/rows/{row}', ['data' => [], 'replace' => 'invalid'], 'replace'],
            ['POST', '/tables/{table}/rows/bulk-create', ['rows' => [[]]], 'rows.0.data'],
            ['POST', '/tables/{table}/rows/bulk-trash', ['row_ids' => ['invalid']], 'row_ids.0'],
            ['POST', '/tables/{table}/views', ['name' => 'View', 'type' => 'invalid'], 'type'],
            ['PATCH', '/tables/{table}/views/{view}', ['config' => ['group_by_column_id' => 'invalid']], 'config.group_by_column_id'],
            ['POST', '/tables/{table}/import', ['format' => 'csv'], 'file'],
            ['POST', '/tables/{table}/export/download-url', ['format' => 'invalid'], 'format'],
            ['POST', '/list-items', ['title' => 'Item', 'priority' => 'invalid'], 'priority'],
            ['PATCH', '/list-items/{item}', ['due_date' => 'tomorrow'], 'due_date'],
            ['PUT', '/list-items/order', ['positions' => [['id' => 'item']]], 'positions.0.position'],
            ['POST', '/list-items/{item}/comments', ['content' => ''], 'content'],
            ['POST', '/list-statuses', ['name' => 'Open', 'is_done' => 'invalid'], 'is_done'],
            ['PATCH', '/list-statuses/{status}', ['is_default' => 'invalid'], 'is_default'],
            ['PUT', '/list-statuses/order', ['positions' => []], 'positions'],
            ['POST', '/list-templates', ['name' => 'Template'], 'default_title'],
            ['PATCH', '/list-templates/{template}', ['estimated_cost' => -2], 'estimated_cost'],
            ['POST', '/list-templates/{template}/items', ['title' => 'Item'], 'parent_id'],
        ];

        foreach ($invalidBodies as [$method, $path, $body, $field]) {
            $this->operation($method, $path, 422, $params, $body)->assertJsonValidationErrors($field);
        }

        foreach ([
            '/tables', '/tables/stats', '/tables/{table}/columns', '/tables/{table}/rows', '/tables/{table}/views',
            '/list-items', '/list-items/{item}/comments', '/list-statuses', '/list-templates', '/list-assignees', '/list-channels',
        ] as $path) {
            $this->operation('GET', $path, 422, $params, query: ['limit' => 101])->assertJsonValidationErrors('limit');
        }

        $this->operation('GET', '/tables/{table}/export', 422, $params, query: ['format' => 'invalid'])->assertJsonValidationErrors('format');
        $this->operation('DELETE', '/list-statuses/{status}', 422, $params, query: ['replacement_status' => str_repeat('a', 51)])
            ->assertJsonValidationErrors('replacement_status');
    }

    private function url(string $path, array $params = [], array $query = []): string
    {
        $params += ['workspace' => $this->workspace->id];
        $url = preg_replace_callback('/\{(\w+)\}/', static fn (array $match): string => rawurlencode($params[$match[1]]), '/api/v1'.self::PREFIX.$path);

        return $url.($query === [] ? '' : '?'.http_build_query($query));
    }

    private function operation(string $method, string $path, int $status, array $params = [], array $body = [], array $query = []): TestResponse
    {
        return $this->assertOpenApi($this->json($method, $this->url($path, $params, $query), $body, str_ends_with($path, '/purge') || $method === 'POST' && in_array($path, ['/list-templates/{template}/items', '/list-templates', '/list-statuses', '/list-items/{item}/comments', '/list-items', '/tables/{table}/import', '/tables/{table}/views', '/tables/{table}/rows/bulk-create', '/tables/{table}/rows', '/tables/{table}/columns', '/tables/{table}/duplicate', '/tables'], true) ? ['Idempotency-Key' => (string) Str::uuid()] : []), $method, self::PREFIX.$path, $status);
    }
}
