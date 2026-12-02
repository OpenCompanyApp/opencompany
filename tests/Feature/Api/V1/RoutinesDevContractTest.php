<?php

namespace Tests\Feature\Api\V1;

use App\Http\Middleware\HandleInertiaRequests;
use App\Jobs\RunRoutineJob;
use App\Models\Routine;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Bus;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Covers every area operation against the spec and tests concealment before side effects. */
class RoutinesDevContractTest extends TestCase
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

    /** @return iterable<string, array{string, string, string}> */
    public static function operations(): iterable
    {
        yield 'list' => ['GET', '/routines', '/routines'];
        yield 'create' => ['POST', '/routines', '/routines'];
        yield 'show' => ['GET', '/routines/{routine}', '/routines/example'];
        yield 'update' => ['PATCH', '/routines/{routine}', '/routines/example'];
        yield 'delete' => ['DELETE', '/routines/{routine}', '/routines/example'];
        yield 'trash' => ['GET', '/routines/trash', '/routines/trash'];
        yield 'restore' => ['POST', '/routines/{routine}/restore', '/routines/example/restore'];
        yield 'purge' => ['DELETE', '/routines/{routine}/purge', '/routines/example/purge'];
        yield 'history' => ['GET', '/routines/{routine}/runs', '/routines/example/runs'];
        yield 'dispatch' => ['POST', '/routines/{routine}/run', '/routines/example/run'];
        yield 'revisions' => ['GET', '/routines/{routine}/script-revisions', '/routines/example/script-revisions'];
        yield 'source' => ['GET', '/routines/{routine}/script-revisions/{revision}', '/routines/example/script-revisions/10000000-0000-4000-8000-000000000001'];
        yield 'bulk delete' => ['POST', '/routines/bulk-trash', '/routines/bulk-trash'];
        yield 'bulk dispatch' => ['POST', '/routines/bulk-run', '/routines/bulk-run'];
        yield 'forecast' => ['GET', '/routine-schedule-preview', '/routine-schedule-preview'];
        yield 'catalog' => ['GET', '/developer/tool-catalog', '/developer/tool-catalog'];
        yield 'console' => ['POST', '/developer/execute-code', '/developer/execute-code'];
    }

    #[DataProvider('operations')]
    public function test_operations_enforce_authentication_membership_and_viewer_write_policy(string $method, string $template, string $path): void
    {
        $this->contract($method, $template, $path, 401)->assertJsonPath('code', 'unauthenticated');

        $human = User::factory()->create();
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign']);
        $this->actingAs($human);
        $this->contract($method, $template, $path, 404, workspace: $foreign->id)
            ->assertExactJson(['message' => 'Not found.', 'code' => 'not_found']);

        if ($method !== 'GET') {
            WorkspaceMember::where('workspace_id', $this->workspace->id)
                ->where('user_id', $human->id)->update(['role' => 'viewer']);
            $this->contract($method, $template, $path, 403)->assertJsonPath('code', 'role_read_only');
        }
    }

    public function test_legacy_pages_redirect_to_the_configured_spa_and_keep_bookmark_queries(): void
    {
        $this->actingAs(User::factory()->create());
        config(['app.spa_base_path' => '/preview/']);
        $version = app(HandleInertiaRequests::class)->version(Request::create('/'));

        foreach ([
            '/routines',
            '/routines/create',
            '/routines/example/edit',
            '/developer/tools',
            '/developer/code-console',
        ] as $path) {
            $bookmark = '/w/'.$this->workspace->slug.$path.'?source=old%2Fbookmark&tag=one&tag=two';
            $this->get($bookmark)->assertStatus(302)->assertHeader('Location', '/preview'.$bookmark);
            $this->get($bookmark, ['X-Inertia' => 'true', 'X-Inertia-Version' => $version ?? ''])
                ->assertStatus(409)->assertHeader('X-Inertia-Location', '/preview'.$bookmark);
        }
    }

    public function test_routine_crud_and_cursor_navigation(): void
    {
        $human = User::factory()->create();
        $agent = User::factory()->agent()->create();
        $this->actingAs($human);

        $this->contract('POST', '/routines', '/routines', 422, [
            'agent_id' => $agent->id,
            'cron_expression' => 'invalid',
        ])->assertJsonValidationErrors(['name', 'instructions', 'cron_expression']);

        $input = [
            'name' => 'Same name',
            'agent_id' => $agent->id,
            'instructions' => 'Summarize yesterday.',
            'cron_expression' => '0 9 * * *',
            'keep_history' => false,
        ];

        $firstId = $this->contract('POST', '/routines', '/routines', 201, $input)
            ->assertJsonPath('agent.id', $agent->id)
            ->assertJsonPath('keep_history', false)
            ->assertJsonPath('is_active', true)
            ->json('id');
        $secondId = $this->contract('POST', '/routines', '/routines', 201, $input)->json('id');
        $this->assertPages('/routines', '/routines', [$firstId, $secondId]);
        $path = '/routines/'.$firstId;
        $template = '/routines/{routine}';
        $this->contract('GET', $template, $path, 200)->assertJsonPath('id', $firstId);
        $this->contract('PATCH', $template, $path, 422, ['notify' => 'sometimes', 'is_active' => 'false'])
            ->assertJsonValidationErrors(['notify', 'is_active']);
        $this->contract('PATCH', $template, $path, 200, ['is_active' => false, 'instructions' => 'Summarize today.'])
            ->assertJsonPath('is_active', false)
            ->assertJsonPath('version', 2);
        $this->contract('PATCH', $template, $path, 200, ['is_active' => true])->assertJsonPath('is_active', true);
        $this->contract('DELETE', $template, $path, 204);
        $this->contract('GET', $template, $path, 404)->assertJsonPath('code', 'not_found');
    }

    public function test_foreign_assignments_and_objects_are_concealed_before_dispatch_or_deletion(): void
    {
        Bus::fake();
        $human = User::factory()->create();
        $this->actingAs($human);
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign']);
        $foreignAgent = User::factory()->agent()->create(['workspace_id' => $foreign->id]);
        $foreignRoutine = $this->routine($foreignAgent, 'foreign-routine');
        $own = $this->routine(User::factory()->agent()->create(), 'local-routine');
        $input = [
            'name' => 'Cross-tenant assignment',
            'agent_id' => $foreignAgent->id,
            'instructions' => 'Summarize yesterday.',
            'cron_expression' => '0 9 * * *',
        ];
        $this->contract('POST', '/routines', '/routines', 404, $input);
        $this->contract('PATCH', '/routines/{routine}', '/routines/'.$own->id, 404, ['agent_id' => $foreignAgent->id]);

        $id = $foreignRoutine->id;
        foreach ([
            ['GET', '', ''], ['PATCH', '', ''], ['DELETE', '', ''],
            ['POST', '/run', '/run'], ['GET', '/runs', '/runs'],
            ['GET', '/script-revisions', '/script-revisions'],
            ['GET', '/script-revisions/{revision}', '/script-revisions/'.Str::uuid()],
        ] as [$method, $template, $suffix]) {
            $this->contract($method, '/routines/{routine}'.$template, '/routines/'.$id.$suffix, 404);
        }
        foreach (['/routines/bulk-trash', '/routines/bulk-run'] as $path) {
            $this->contract('POST', $path, $path, 404, ['routine_ids' => [$own->id, $id]]);
            $this->contract('POST', $path, $path, 422, ['routine_ids' => [$own->id, $own->id]])
                ->assertJsonPath('code', 'validation_failed');
        }

        $foreignRoutine->delete();
        $this->contract('POST', '/routines/{routine}/restore', '/routines/'.$id.'/restore', 404);
        $this->contract('DELETE', '/routines/{routine}/purge', '/routines/'.$id.'/purge', 404);
        $this->assertSoftDeleted($foreignRoutine);

        Bus::assertNothingDispatched();
        $this->assertModelExists($own);
        $this->assertModelExists($foreignRoutine);
    }

    public function test_run_dispatch_history_and_bulk_commands(): void
    {
        Bus::fake();
        $human = User::factory()->create();
        $agent = User::factory()->agent()->create();
        $active = $this->routine($agent, 'active');
        $batch = $this->routine($agent, 'batch-active');
        $paused = $this->routine($agent, 'paused', ['is_active' => false]);
        $builtin = $this->routine($agent, 'builtin', ['kind' => 'builtin']);
        $this->actingAs($human);
        $path = '/routines/'.$active->id.'/runs';
        $template = '/routines/{routine}/runs';
        $malformed = new \Illuminate\Pagination\Cursor(['created_at' => '0000-01-01 00:00:00', 'id' => (string) Str::uuid()]);
        $this->contract('GET', $template, $path.'?cursor='.$malformed->encode(), 422)->assertJsonValidationErrors(['cursor']);
        $this->contract('POST', '/routines/{routine}/run', '/routines/'.$active->id.'/run', 202)
            ->assertExactJson(['triggered' => 1, 'skipped' => 0]);
        $this->contract('POST', '/routines/bulk-run', '/routines/bulk-run', 202, [
            'routine_ids' => [$batch->id, $paused->id],
        ])->assertExactJson(['triggered' => 1, 'skipped' => 1]);
        Bus::assertDispatchedTimes(RunRoutineJob::class, 2);

        $taskIds = [];
        for ($run = 1; $run <= 2; $run++) {
            $taskIds[] = Task::create([
                'id' => (string) Str::uuid(),
                'workspace_id' => $this->workspace->id,
                'title' => 'Routine run',
                'agent_id' => $agent->id,
                'requester_id' => $human->id,
                'source' => Task::SOURCE_ROUTINE,
                'status' => Task::STATUS_FAILED,
                'context' => ['routine_id' => $active->id, 'run_number' => $run, 'routine_version' => 1],
                'result' => ['error' => ['message' => 'Execution failed'], 'execution_time_ms' => 12.5],
            ])->id;
        }
        $this->assertPages($template, $path, $taskIds);
        $this->contract('GET', $template, $path, 200)
            ->assertJsonPath('data.0.result.error', 'Execution failed')
            ->assertJsonPath('data.0.result.duration_ms', 12.5);
        $this->contract('DELETE', '/routines/{routine}', '/routines/'.$builtin->id, 422)
            ->assertJsonValidationErrors('routine');
        $this->contract('POST', '/routines/bulk-trash', '/routines/bulk-trash', 200, [
            'routine_ids' => [$active->id, $paused->id, $builtin->id],
        ])->assertExactJson(['deleted' => 2]);
        $this->assertModelExists($builtin);
        $this->assertSoftDeleted($active);
        $this->assertSoftDeleted($paused);
        $this->contract('GET', '/routines/trash', '/routines/trash', 200)->assertJsonCount(2, 'data');
        $this->contract('POST', '/routines/{routine}/run', '/routines/'.$active->id.'/run', 404);
        Bus::assertDispatchedTimes(RunRoutineJob::class, 2);

        // A restore retains Work history and resumes from a future schedule slot.
        $this->travel(2)->days();
        $this->contract('POST', '/routines/{routine}/restore', '/routines/'.$active->id.'/restore', 204);
        $this->assertTrue($active->fresh()->next_run_at->isFuture());
        $this->contract('GET', $template, $path, 200)->assertJsonCount(2, 'data');

        $this->workspace->update(['governance_preset' => 'company']);
        $this->contract('DELETE', '/routines/{routine}/purge', '/routines/'.$paused->id.'/purge', 202)
            ->assertJsonPath('approval.type', 'purge');
        $this->workspace->update(['governance_preset' => 'personal']);
        $this->contract('DELETE', '/routines/{routine}/purge', '/routines/'.$paused->id.'/purge', 204);
        $this->assertModelMissing($paused);
    }

    public function test_ruby_edits_admit_the_body_and_keep_source_history_immutable(): void
    {
        $this->actingAs(User::factory()->create());
        $agent = User::factory()->agent()->create();
        $original = 'puts "initial"';
        $input = [
            'name' => 'Script',
            'kind' => 'script',
            'agent_id' => $agent->id,
            'cron_expression' => '0 9 * * *',
        ];
        $this->contract('POST', '/routines', '/routines', 422, $input + ['script' => 'def invalid('])
            ->assertJsonValidationErrors('script');
        $id = $this->contract('POST', '/routines', '/routines', 201, $input + ['script' => $original])->json('id');
        $path = '/routines/'.$id;
        $template = '/routines/{routine}';
        $revisions = '/script-revisions';
        $revisionId = $this->contract('GET', $template.$revisions, $path.$revisions, 200)
            ->assertJsonMissingPath('data.0.source')->json('data.0.id');
        $this->contract('PATCH', $template, $path, 200, ['script' => 'puts "second"'])->assertJsonPath('version', 2);
        $ids = $this->contract('GET', $template.$revisions, $path.$revisions, 200)->json('data.*.id');
        $this->assertCount(2, $ids);
        $this->assertPages($template.$revisions, $path.$revisions, $ids);
        $this->contract('GET', $template.$revisions.'/{revision}', $path.$revisions.'/'.$revisionId, 200)
            ->assertJsonPath('source', $original)->assertJsonPath('status', 'validated');
        $wrongParent = $this->routine($agent, 'unrelated');
        $this->contract('GET', $template.$revisions.'/{revision}', '/routines/'.$wrongParent->id.$revisions.'/'.$revisionId, 404);
    }

    public function test_schedule_calculations_validate_syntax_timezone_and_unreachable_dates(): void
    {
        $this->actingAs(User::factory()->create());
        $this->travelTo(now()->setDate(2026, 12, 2)->setTime(2, 0));
        $path = '/routine-schedule-preview';
        $query = http_build_query(['cron_expression' => '0 9 * * *', 'timezone' => 'Europe/Brussels']);
        $this->contract('GET', $path, $path.'?'.$query, 200)
            ->assertJsonCount(5, 'next_runs')->assertJsonPath('next_runs.0', '2026-12-02T08:00:00.000000Z');

        $this->contract('GET', $path, $path.'?timezone=bad&cron_expression=bad', 422)
            ->assertJsonValidationErrors(['cron_expression', 'timezone']);
        $this->contract('GET', $path, $path.'?cron_expression='.urlencode('0 9 31 2 *'), 422)
            ->assertJsonValidationErrors('cron_expression');
    }

    public function test_catalog_and_isolated_console_keep_their_contract_with_or_without_agents(): void
    {
        $this->actingAs(User::factory()->create());
        $catalog = '/developer/tool-catalog';
        $this->contract('GET', $catalog, $catalog, 200)->assertJsonCount(0, 'static_docs');
        User::factory()->agent()->create();
        $this->contract('GET', $catalog, $catalog, 200)
            ->assertJsonStructure(['groups' => [['tools', 'code_namespace']], 'static_docs']);

        $path = '/developer/execute-code';
        $this->contract('POST', $path, $path, 422, ['mode' => 'unrecognized'])->assertJsonValidationErrors(['code', 'mode']);
        $this->contract('POST', $path, $path, 200, ['code' => 'puts "hello"; 6 * 7', 'mode' => 'validate'])
            ->assertJsonPath('validated_only', true)->assertJsonPath('output', '')->assertJsonPath('error', null);
        $this->contract('POST', $path, $path, 200, ['code' => 'puts "hello"; 6 * 7'])
            ->assertJsonPath('return_value', 42)->assertJsonPath('error', null);
        $this->contract('POST', $path, $path, 200, ['code' => 'def invalid(', 'mode' => 'validate'])
            ->assertJsonStructure(['error' => ['type', 'message', 'line', 'column']]);
        $this->contract('POST', $path, $path, 200, ['code' => 'app.chat.send_message()'])
            ->assertJsonStructure(['error' => ['message']])->assertJsonPath('error.effect_status', 'none');
    }

    private function routine(User $agent, string $id, array $fields = []): Routine
    {
        return Routine::create($fields + [
            'id' => $id,
            'workspace_id' => $agent->workspace_id,
            'name' => $id,
            'agent_id' => $agent->id,
            'instructions' => 'Summarize the day.',
            'cron_expression' => '0 9 * * *',
            'timezone' => 'UTC',
            'is_active' => true,
            'keep_history' => true,
        ]);
    }

    /** Test both directions and ensure a malformed cursor never reaches a tenant query. */
    private function assertPages(string $template, string $path, array $expected): void
    {
        $first = $this->contract('GET', $template, $path.'?limit=1', 200)->assertJsonPath('meta.has_more', true);
        $second = $this->contract('GET', $template, $path.'?limit=1&cursor='.$first->json('meta.next_cursor'), 200)
            ->assertJsonPath('meta.has_more', false);
        $this->assertEqualsCanonicalizing($expected, [$first->json('data.0.id'), $second->json('data.0.id')]);
        $this->contract('GET', $template, $path.'?limit=1&cursor='.$second->json('meta.prev_cursor'), 200)
            ->assertExactJson($first->json());
        $this->contract('GET', $template, $path.'?cursor=junk', 422)->assertJsonValidationErrors('cursor');
    }

    private function contract(string $method, string $template, string $path, int $status, array $body = [], ?string $workspace = null): TestResponse
    {
        return $this->assertOpenApi(
            $this->json($method, '/api/v1/workspaces/'.($workspace ?? $this->workspace->id).$path, $body, str_ends_with($template, '/purge') || $method === 'POST' && in_array($template, ['/routines/bulk-run', '/routines/{routine}/run', '/routines'], true) ? ['Idempotency-Key' => (string) Str::uuid()] : []),
            $method,
            self::PREFIX.$template,
            $status,
        );
    }
}
