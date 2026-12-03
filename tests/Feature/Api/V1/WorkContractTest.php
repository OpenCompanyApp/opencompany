<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Authorization\Application\ApprovalResolutionPolicy;
use App\Events\WorkApprovalChanged;
use App\Events\WorkTaskChanged;
use App\Jobs\AgentRespondJob;
use App\Models\AgentRunRecord;
use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\DirectMessage;
use App\Models\Message;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Event;
use Illuminate\Support\Facades\Queue;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises the public work contract through authenticated HTTP requests. */
class WorkContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PREFIX = '/workspaces/{workspace}';

    private function callWork(string $method, string $path, int $status, array $body = [], array $parameters = [], array $headers = []): TestResponse
    {
        $url = '/api/v1'.strtr(self::PREFIX.$path, [
            '{workspace}' => $this->workspace->id,
            ...$parameters,
        ]);

        if ($method === 'POST' && in_array($path, ['/agent-runs/{run}/revert', '/tasks/{task}/transition'], true)) {
            $headers += ['Idempotency-Key' => (string) Str::uuid()];
        }

        return $this->assertOpenApi(
            $this->json($method, $url, $body, $headers),
            $method, self::PREFIX.explode('?', $path)[0], $status,
        );
    }

    /** @return iterable<string, array{string, string}> */
    public static function routes(): iterable
    {
        foreach ([
            'GET' => ['/tasks', '/tasks/counts', '/tasks/{task}', '/tasks/{task}/subtasks',
                '/tasks/{task}/steps', '/tasks/{task}/steps/{step}', '/agent-runs', '/agent-runs/{run}',
                '/approvals', '/approvals/counts', '/approvals/{approval}', '/activity', '/work-participants', '/work-status', '/token-usage'],
            'POST' => ['/tasks', '/tasks/{task}/transition', '/tasks/{task}/steps',
                '/tasks/{task}/steps/{step}/complete', '/agent-runs/{run}/revert',
                '/approvals', '/approvals/{approval}/decide'],
            'PATCH' => ['/tasks/{task}', '/tasks/{task}/steps/{step}'],
            'DELETE' => ['/tasks/{task}'],
        ] as $method => $paths) {
            foreach ($paths as $path) {
                yield "$method $path" => [$method, $path];
            }
        }
    }

    #[DataProvider('routes')]
    public function test_work_routes_enforce_the_authentication_and_tenant_boundary(string $method, string $path): void
    {
        $ids = array_fill_keys(['{task}', '{step}', '{approval}', '{run}'], (string) Str::uuid());
        $this->callWork($method, $path, 401, parameters: $ids)->assertJsonPath('code', 'unauthenticated');

        $viewer = User::factory()->create();
        $this->actingAs($viewer);
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign-work']);
        $this->callWork($method, $path, 404, parameters: ['{workspace}' => $foreign->id] + $ids)
            ->assertJsonPath('code', 'not_found');

        if ($method !== 'GET') {
            WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $viewer->id)
                ->update(['role' => 'viewer']);
            $this->callWork($method, $path, 403, parameters: $ids)->assertJsonPath('code', 'role_read_only');
        }
    }

    public function test_task_and_approval_creation_revalidate_channel_on_every_replay(): void
    {
        $human = User::factory()->create();
        $this->actingAs($human);
        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'private']);
        $channel->members()->create(['user_id' => $human->id, 'role' => 'member']);
        $key = ['Idempotency-Key' => 'authorized-channel'];
        $task = ['title' => 'Review', 'channel_id' => $channel->id, 'agent_id' => $agent->id];
        $approval = ['title' => 'Review', 'type' => 'access', 'requester_id' => $agent->id, 'channel_id' => $channel->id];

        foreach (['/tasks' => $task, '/approvals' => $approval] as $path => $body) {
            $first = $this->callWork('POST', $path, 201, $body, headers: $key);
            $this->callWork('POST', $path, 201, $body, headers: $key)->assertExactJson($first->json());
        }

        $channel->members()->where('user_id', $human->id)->delete();
        foreach (['/tasks' => $task, '/approvals' => $approval] as $path => $body) {
            $this->callWork('POST', $path, 404, $body, headers: $key)->assertJsonPath('code', 'not_found');
        }
    }

    public function test_task_lifecycle_and_child_resources_use_scoped_ids(): void
    {
        $human = User::factory()->create();
        $this->actingAs($human);

        $this->callWork('POST', '/tasks', 422)->assertJsonValidationErrors(['title']);
        $this->callWork('POST', '/tasks', 422, ['title' => 'Draft'])->assertJsonValidationErrors(['idempotency_key']);
        $newTask = ['title' => 'Draft', 'priority' => 'high'];
        $key = ['Idempotency-Key' => 'new-task'];
        $created = $this->callWork('POST', '/tasks', 201, $newTask, headers: $key)
            ->assertJsonPath('requester_id', $human->id)->assertJsonPath('status', 'pending');
        $this->callWork('POST', '/tasks', 201, array_reverse($newTask, true), headers: $key)
            ->assertExactJson($created->json());
        $this->callWork('POST', '/tasks', 409, ['title' => 'Duplicate payload'], headers: $key);

        $task = $created->json('id');
        $path = ['{task}' => $task];
        $this->callWork('PATCH', '/tasks/{task}', 422, ['title' => ''], $path)->assertJsonValidationErrors(['title']);
        $this->callWork('PATCH', '/tasks/{task}', 200, ['title' => 'Updated draft'], $path)
            ->assertJsonPath('title', 'Updated draft');

        $this->callWork('POST', '/tasks', 201, ['title' => 'Review', 'parent_task_id' => $task], headers: [
            'Idempotency-Key' => 'child-task',
        ])->assertJsonPath('parent_task_id', $task);
        $this->callWork('GET', '/tasks/counts', 200)->assertJsonPath('total', 1);
        $this->callWork('GET', '/tasks/{task}/subtasks', 200, parameters: $path)->assertJsonCount(1, 'data');

        $this->callWork('POST', '/tasks/{task}/steps', 422, [], $path)->assertJsonValidationErrors(['description']);
        $step = $this->callWork('POST', '/tasks/{task}/steps', 201, ['description' => 'Collect notes'], $path, [
            'Idempotency-Key' => 'new-step',
        ])->json('id');
        $stepPath = $path + ['{step}' => $step];
        $this->callWork('GET', '/tasks/{task}/steps', 200, parameters: $path)->assertJsonPath('data.0.id', $step);
        $this->callWork('GET', '/tasks/{task}/steps/{step}', 200, parameters: $stepPath)->assertJsonPath('task_id', $task);
        $this->callWork('PATCH', '/tasks/{task}/steps/{step}', 422, ['step_type' => 'unknown'], $stepPath)->assertJsonValidationErrors(['step_type']);
        $this->callWork('PATCH', '/tasks/{task}/steps/{step}', 200, ['step_type' => 'decision'], $stepPath)
            ->assertJsonPath('step_type', 'decision');
        $this->callWork('POST', '/tasks/{task}/steps/{step}/complete', 200, parameters: $stepPath)
            ->assertJsonPath('status', 'completed');

        $this->callWork('POST', '/tasks/{task}/transition', 422, ['action' => 'unknown'], $path)->assertJsonValidationErrors(['action']);
        foreach (['start' => 'active', 'pause' => 'paused', 'resume' => 'active', 'complete' => 'completed'] as $action => $state) {
            $this->callWork('POST', '/tasks/{task}/transition', 200, ['action' => $action], $path)->assertJsonPath('status', $state);
        }
        $this->callWork('POST', '/tasks/{task}/transition', 409, ['action' => 'start'], $path);

        $this->callWork('GET', '/tasks/{task}', 200, parameters: $path)
            ->assertJsonPath('status', 'completed')->assertJsonPath('steps.0.id', $step)->assertJsonCount(1, 'subtasks');
        $foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'foreign-task']);
        $foreignTask = $this->task($human, $foreign);
        $this->callWork('GET', '/tasks/{task}', 404, parameters: ['{task}' => $foreignTask->id]);
        $this->callWork('POST', '/tasks', 404, ['title' => 'Foreign child', 'parent_task_id' => $foreignTask->id], headers: [
            'Idempotency-Key' => 'foreign-child',
        ]);
        $this->callWork('DELETE', '/tasks/{task}', 204, parameters: $path)->assertNoContent();
    }

    public function test_task_and_activity_keysets_are_stable_across_equal_timestamps(): void
    {
        $human = User::factory()->create();
        $this->actingAs($human);
        $now = now()->startOfSecond();
        $first = $this->task($human, $this->workspace, [
            'status' => 'completed', 'created_at' => $now, 'started_at' => $now->copy()->subMinute(), 'completed_at' => $now,
        ]);
        $second = $this->task($human, $this->workspace, [
            'status' => 'completed', 'created_at' => $now, 'started_at' => $now->copy()->subMinute(), 'completed_at' => $now,
        ]);

        foreach (['/tasks', '/activity?type=task_completed'] as $path) {
            $list = $path.(str_contains($path, '?') ? '&' : '?').'limit=1';
            $page = $this->callWork('GET', $list, 200)->assertJsonPath('meta.has_more', true);
            $last = $this->callWork('GET', $list.'&cursor='.$page->json('meta.next_cursor'), 200)
                ->assertJsonPath('meta.has_more', false);
            $field = $path === '/tasks' ? 'data.0.id' : 'data.0.subject.id';
            $this->assertEqualsCanonicalizing([$first->id, $second->id], [$page->json($field), $last->json($field)]);
            $this->callWork('GET', $list.'&cursor='.$last->json('meta.prev_cursor'), 200)->assertExactJson($page->json());
            $this->callWork('GET', $list.'&cursor=invalid', 422)->assertJsonValidationErrors(['cursor']);
        }

        $this->callWork('GET', '/tasks?status=unknown', 422)->assertJsonValidationErrors(['status']);
        $this->callWork('GET', '/activity?since=invalid', 422)->assertJsonValidationErrors(['since']);
        $this->callWork('GET', '/activity?type=task_started', 200)->assertJsonCount(2, 'data');
    }

    public function test_approval_scope_is_redacted_and_every_answer_goes_through_the_atomic_resolver(): void
    {
        $human = User::factory()->create();
        $this->actingAs($human);
        $self = ApprovalRequest::factory()->access()->create(['workspace_id' => $this->workspace->id, 'requester_id' => $human->id]);
        $selfPath = ['{approval}' => $self->id];
        $this->callWork('POST', '/approvals/{approval}/decide', 403, ['decision' => 'approved'], $selfPath)
            ->assertJsonPath('code', 'approval_self_resolution_forbidden');

        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id, 'agent_type' => 'workspace-manager']);
        $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id]);
        $body = ['type' => 'access', 'title' => 'Read file', 'requester_id' => $agent->id, 'channel_id' => $channel->id];
        $this->callWork('POST', '/approvals', 422, $body + ['tool_execution_context' => ['op' => 'example']])
            ->assertJsonValidationErrors(['tool_execution_context']);
        $approval = $this->callWork('POST', '/approvals', 201, $body, headers: ['Idempotency-Key' => 'new-approval'])
            ->assertJsonPath('can_resolve', true)->assertJsonPath('required_approvals', 1)->assertJsonPath('decisions', [])->json('id');
        $path = ['{approval}' => $approval];
        ApprovalRequest::findOrFail($approval)->update([
            'tool_execution_context' => ['vfs_approval' => ['subject' => 'files/report', 'approval_tool' => 'read']],
        ]);
        $this->callWork('GET', '/approvals?status=pending&type=access', 200)->assertJsonCount(2, 'data');
        $this->callWork('GET', '/approvals/counts', 200)->assertJsonPath('pending', 2)->assertJsonPath('partially_approved', 0);
        $this->callWork('GET', '/approvals?status=partially_approved', 200)->assertJsonCount(0, 'data');
        $this->callWork('GET', '/approvals/{approval}', 200, parameters: $path)
            ->assertJsonPath('scope', 'read')->assertJsonMissingPath('tool_execution_context')
            ->assertJsonPath('requester.agent_type', 'workspace_manager')->assertJsonMissingPath('requester.email');
        $this->callWork('POST', '/approvals/{approval}/decide', 422, ['decision' => 'rejected', 'scope' => 'broader'], $path)
            ->assertJsonValidationErrors(['scope']);

        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $human->id)->update(['role' => 'member']);
        $this->callWork('POST', '/approvals/{approval}/decide', 403, ['decision' => 'rejected'], $path)
            ->assertJsonPath('code', 'approval_role_required');
        $this->assertDatabaseHas('approval_requests', ['id' => $approval, 'status' => 'pending']);

        WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $human->id)->update(['role' => 'approver']);
        $this->callWork('POST', '/approvals/{approval}/decide', 200, ['decision' => 'rejected'], $path)
            ->assertJsonPath('responder_id', $human->id)->assertJsonPath('can_resolve', false)
            ->assertJsonCount(1, 'decisions')->assertJsonPath('decisions.0.decision', 'rejected')
            ->assertJsonPath('decisions.0.actor.id', $human->id)
            ->assertJsonPath('decisions.0.decided_at', ApprovalRequest::findOrFail($approval)->responded_at->utc()->toISOString());
        $this->callWork('POST', '/approvals/{approval}/decide', 409, ['decision' => 'approved'], $path);
    }

    public function test_activity_omits_unreadable_channel_events_and_reports_work_totals(): void
    {
        $human = User::factory()->create();
        $this->actingAs($human);
        foreach (['public', 'private'] as $type) {
            $channel = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => $type]);
            Message::factory()->create(['channel_id' => $channel->id, 'author_id' => $human->id]);
        }

        $this->callWork('GET', '/activity?type=message', 200)->assertJsonCount(1, 'data');
        $this->callWork('GET', '/work-participants', 200)->assertJsonPath('data.0.id', $human->id);
        $this->callWork('GET', '/work-status', 200)->assertJsonPath('messages_total', 1);
        $this->callWork('GET', '/token-usage?period=all', 200)->assertJsonPath('summary.prompt_tokens', 0);
        $this->callWork('GET', '/token-usage?period=yesterday', 422)->assertJsonValidationErrors(['period']);
    }

    public function test_agent_run_is_visible_through_the_task_and_can_be_reverted(): void
    {
        $human = User::factory()->create();
        $this->actingAs($human);
        $task = $this->task($human, $this->workspace);
        $run = AgentRunRecord::ensureForTask($task, AgentRunRecord::KIND_ASSIGNED_TASK);
        $path = ['{run}' => $run->id];
        $this->callWork('GET', '/agent-runs', 200)->assertJsonPath('data.0.id', $run->id);
        $this->callWork('GET', '/agent-runs/{run}', 200, parameters: $path)->assertJsonPath('task_id', $task->id);
        $this->callWork('GET', '/tasks/{task}', 200, parameters: ['{task}' => $task->id])->assertJsonPath('run.id', $run->id);
        $this->callWork('POST', '/agent-runs/{run}/revert', 422, parameters: $path, headers: ['Idempotency-Key' => ''])
            ->assertJsonValidationErrors('idempotency_key');
        $headers = ['Idempotency-Key' => 'undo-run'];
        $first = $this->callWork('POST', '/agent-runs/{run}/revert', 200, parameters: $path, headers: $headers)
            ->assertExactJson(['reverted' => 0, 'conflicts' => []]);
        $this->callWork('POST', '/agent-runs/{run}/revert', 200, parameters: $path, headers: $headers)
            ->assertExactJson($first->json());
    }

    public function test_work_mutations_emit_the_public_workspace_topics(): void
    {
        Event::fake([WorkTaskChanged::class, WorkApprovalChanged::class]);

        $human = User::factory()->create();
        $this->actingAs($human);
        $task = $this->task($human, $this->workspace);
        $path = ['{task}' => $task->id];
        $headers = ['Idempotency-Key' => 'start-task'];
        $first = $this->callWork('POST', '/tasks/{task}/transition', 200, ['action' => 'start'], $path, $headers);
        $this->callWork('POST', '/tasks/{task}/transition', 200, ['action' => 'start'], $path, $headers)
            ->assertExactJson($first->json());
        Event::assertDispatchedTimes(WorkTaskChanged::class, 1);

        Event::assertDispatched(WorkTaskChanged::class, fn (WorkTaskChanged $event) => $event->broadcastAs() === 'task.updated'
            && array_map(fn ($channel) => $channel->name, $event->broadcastOn()) === [
                'private-workspace.'.$this->workspace->id.'.tasks', 'private-task.'.$task->id,
            ]
            && $event->broadcastWith() === ['refresh' => true]);

        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $approval = ApprovalRequest::factory()->create([
            'workspace_id' => $this->workspace->id, 'requester_id' => $agent->id,
        ]);
        $this->callWork('POST', '/approvals/{approval}/decide', 200, ['decision' => 'approved'], [
            '{approval}' => $approval->id,
        ]);

        Event::assertDispatched(WorkApprovalChanged::class, fn (WorkApprovalChanged $event) => $event->broadcastAs() === 'approval.updated'
            && $event->broadcastOn()[0]->name === 'private-workspace.'.$this->workspace->id.'.approvals'
            && $event->broadcastWith() === ['refresh' => true]);
    }

    public function test_private_chat_work_is_concealed_across_work_search_relationships_and_mutations(): void
    {
        // Rejecting the pending request can resume the agent. This fixture
        // exercises visibility and resolution without invoking an AI provider.
        Queue::fake([AgentRespondJob::class]);

        $viewer = User::factory()->create();
        $participant = User::factory()->create();
        $this->actingAs($participant);
        $this->actingAs($viewer); // Even workspace administrators need channel access.
        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $channel = Channel::factory()->private()->create();
        $channel->members()->create(['user_id' => $participant->id, 'role' => 'member']);
        $foreign = Workspace::create(['name' => 'Other', 'slug' => 'other-channel-work']);
        $foreignChannel = Channel::factory()->public()->create(['workspace_id' => $foreign->id]);
        $root = $this->task($viewer, $this->workspace, ['title' => 'Visibility example root']);
        $hidden = $this->task($participant, $this->workspace, [
            'title' => 'Visibility example private task', 'channel_id' => $channel->id, 'agent_id' => $agent->id,
        ]);
        $hiddenChild = $this->task($participant, $this->workspace, [
            'channel_id' => $channel->id, 'parent_task_id' => $root->id,
        ]);
        $visibleChild = $this->task($viewer, $this->workspace, ['parent_task_id' => $hidden->id]);
        $this->task($participant, $this->workspace, ['channel_id' => $foreignChannel->id]);
        $step = $hidden->addStep('Private step');
        $run = AgentRunRecord::ensureForTask($hidden, AgentRunRecord::KIND_ASSIGNED_TASK);
        $approval = ApprovalRequest::factory()->action()->create([
            'workspace_id' => $this->workspace->id, 'requester_id' => $agent->id, 'channel_id' => $channel->id,
            'title' => 'Private approval',
        ]);
        $standalone = ApprovalRequest::factory()->action()->create([
            'workspace_id' => $this->workspace->id, 'requester_id' => $agent->id,
        ]);

        $agent->update(['awaiting_approval_id' => $approval->id, 'awaiting_delegation_ids' => [$hidden->id]]);
        $agentPath = ['{agent}' => $agent->id];
        $this->callWork('GET', '/agents/{agent}', 200, parameters: $agentPath)
            ->assertJsonPath('awaiting_approval_id', null)->assertJsonPath('awaiting_delegation_ids', []);

        $this->callWork('GET', '/tasks', 200)->assertJsonCount(1, 'data')->assertJsonPath('data.0.id', $root->id);
        $this->callWork('GET', '/tasks/counts', 200)->assertJsonPath('total', 1);
        $this->callWork('GET', '/tasks/{task}', 200, parameters: ['{task}' => $root->id])
            ->assertJsonPath('subtask_count', 0)->assertJsonCount(0, 'subtasks');
        $this->callWork('GET', '/tasks/{task}/subtasks', 200, parameters: ['{task}' => $root->id])
            ->assertJsonCount(0, 'data');
        $this->callWork('GET', '/tasks/{task}', 200, parameters: ['{task}' => $visibleChild->id])
            ->assertJsonPath('parent_task_id', null)->assertJsonPath('parent_task', null);
        $this->callWork('GET', '/search?q=Visibility%20example&type=tasks&limit=1', 200)
            ->assertJsonPath('data.0.id', $root->id)->assertJsonPath('meta.has_more', false);
        $this->callWork('GET', '/agent-runs', 200)->assertJsonCount(0, 'data');
        $this->callWork('GET', '/agent-runs/{run}', 404, parameters: ['{run}' => $run->id]);
        $this->callWork('POST', '/agent-runs/{run}/revert', 404, parameters: ['{run}' => $run->id]);
        $this->callWork('GET', '/approvals', 200)->assertJsonCount(1, 'data')->assertJsonPath('data.0.id', $standalone->id);
        $this->callWork('GET', '/approvals/counts', 200)->assertJsonPath('pending', 1);
        $this->callWork('GET', '/work-status', 200)->assertJsonPath('pending_approvals', 1);
        $this->callWork('GET', '/activity?type=approval_needed', 200)->assertJsonCount(1, 'data');

        $taskPath = ['{task}' => $hidden->id, '{step}' => $step->id];
        $this->callWork('GET', '/tasks/{task}', 404, parameters: $taskPath);
        $this->callWork('GET', '/tasks/{task}/steps/{step}', 404, parameters: $taskPath);
        $this->callWork('PATCH', '/tasks/{task}', 404, ['title' => 'Changed'], $taskPath);
        $this->callWork('DELETE', '/tasks/{task}', 404, parameters: $taskPath);
        $this->callWork('POST', '/tasks/{task}/transition', 404, ['action' => 'start'], $taskPath);
        $this->callWork('POST', '/tasks/{task}/steps/{step}/complete', 404, parameters: $taskPath);
        $this->callWork('POST', '/tasks', 404, ['title' => 'New child', 'parent_task_id' => $hidden->id],
            headers: ['Idempotency-Key' => 'hidden-parent']);
        $this->callWork('POST', '/tasks', 404, ['title' => 'New task', 'channel_id' => $channel->id],
            headers: ['Idempotency-Key' => 'hidden-channel-task']);
        $approvalPath = ['{approval}' => $approval->id];
        $this->callWork('GET', '/approvals/{approval}', 404, parameters: $approvalPath);
        $this->callWork('POST', '/approvals/{approval}/decide', 404, ['decision' => 'rejected'], $approvalPath);
        $this->callWork('POST', '/approvals', 404, [
            'type' => 'action', 'title' => 'New approval', 'requester_id' => $agent->id, 'channel_id' => $channel->id,
        ], headers: ['Idempotency-Key' => 'hidden-channel-approval']);
        $this->callWork('POST', '/tasks/{task}/transition', 200, ['action' => 'cancel'], ['{task}' => $root->id]);
        $this->assertSame('pending', $hiddenChild->fresh()->status);
        $this->assertSame('pending', $approval->fresh()->status);
        $this->assertSame(ApprovalResolutionPolicy::DENY_CHANNEL, app(ApprovalResolutionPolicy::class)->decide($approval, $viewer)['code']);

        $this->actingAs($participant);
        $this->callWork('GET', '/agents/{agent}', 200, parameters: $agentPath)
            ->assertJsonPath('awaiting_approval_id', $approval->id)->assertJsonPath('awaiting_delegation_ids', [$hidden->id]);
        $this->callWork('GET', '/tasks/{task}', 200, parameters: $taskPath)->assertJsonPath('steps.0.id', $step->id);
        $this->callWork('GET', '/tasks/{task}/subtasks', 200, parameters: ['{task}' => $root->id])
            ->assertJsonPath('data.0.id', $hiddenChild->id);
        $this->callWork('GET', '/search?q=Visibility%20example&type=tasks&limit=1', 200)
            ->assertJsonPath('meta.has_more', true);
        $this->callWork('GET', '/approvals/{approval}', 200, parameters: $approvalPath)->assertJsonPath('id', $approval->id);
        $this->callWork('POST', '/approvals/{approval}/decide', 200, ['decision' => 'rejected'], $approvalPath);
    }

    public function test_dm_participants_can_read_work_and_broadcasts_contain_only_a_refresh_signal(): void
    {
        $participant = User::factory()->create();
        $outsider = User::factory()->create();
        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $dm = Channel::factory()->dm()->create();
        // DMs also support historical participant links without membership rows.
        DirectMessage::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $this->workspace->id, 'channel_id' => $dm->id,
            'user1_id' => $participant->id, 'user2_id' => $agent->id,
        ]);
        $task = $this->task($participant, $this->workspace, ['channel_id' => $dm->id]);
        $approval = ApprovalRequest::factory()->create([
            'workspace_id' => $this->workspace->id, 'requester_id' => $agent->id, 'channel_id' => $dm->id,
        ]);

        $this->actingAs($outsider);
        $this->callWork('GET', '/tasks/{task}', 404, parameters: ['{task}' => $task->id]);
        $this->callWork('GET', '/approvals/{approval}', 404, parameters: ['{approval}' => $approval->id]);

        $this->actingAs($participant);
        $this->callWork('GET', '/tasks/{task}', 200, parameters: ['{task}' => $task->id]);
        $this->callWork('GET', '/approvals/{approval}', 200, parameters: ['{approval}' => $approval->id]);
        foreach ([new WorkTaskChanged($task), new WorkApprovalChanged($approval)] as $event) {
            $this->assertSame(['refresh' => true], $event->broadcastWith());
        }
    }

    public function test_work_replays_recheck_channel_visibility_after_membership_is_revoked(): void
    {
        $reader = User::factory()->create();
        $this->actingAs($reader);
        $channel = Channel::factory()->private()->create();
        $channel->members()->create(['user_id' => $reader->id, 'role' => 'member']);
        $task = $this->task($reader, $this->workspace, ['channel_id' => $channel->id]);
        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $path = ['{task}' => $task->id];
        $transitionKey = ['Idempotency-Key' => 'private-start'];
        $approvalKey = ['Idempotency-Key' => 'private-approval'];
        $approval = [
            'type' => 'action', 'title' => 'Private request', 'requester_id' => $agent->id, 'channel_id' => $channel->id,
        ];

        $this->callWork('POST', '/tasks/{task}/transition', 200, ['action' => 'start'], $path, $transitionKey);
        $this->callWork('POST', '/approvals', 201, $approval, headers: $approvalKey);

        $channel->members()->where('user_id', $reader->id)->delete();
        $this->callWork('POST', '/tasks/{task}/transition', 404, ['action' => 'start'], $path, $transitionKey);
        $this->callWork('POST', '/approvals', 404, $approval, headers: $approvalKey);
    }

    private function task(User $requester, Workspace $workspace, array $fields = []): Task
    {
        return Task::create($fields + [
            'id' => (string) Str::uuid(), 'workspace_id' => $workspace->id, 'requester_id' => $requester->id,
            'title' => 'Test task', 'type' => 'custom', 'status' => 'pending', 'priority' => 'normal', 'source' => 'manual',
        ]);
    }
}
