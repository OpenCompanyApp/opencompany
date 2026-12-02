<?php

namespace Tests\Feature\Domain\Work;

use App\Domain\Work\Application\ManageTasks;
use App\Jobs\ExecuteAgentTaskJob;
use App\Models\Channel;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Contracts\Bus\Dispatcher;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Bus;
use Illuminate\Support\Str;
use Mockery;
use Tests\TestCase;

class ManageTasksTest extends TestCase
{
    use RefreshDatabase;

    public function test_manual_task_lifecycle_and_steps_are_workspace_scoped(): void
    {
        $requester = User::factory()->create(['type' => 'human']);
        $this->actingAs($requester);
        $tasks = app(ManageTasks::class);

        $task = $tasks->create($requester, [
            'title' => 'Prepare briefing',
            'description' => 'Collect notes',
            'requesterId' => $requester->id,
        ]);

        $started = $tasks->start($requester, $task->id);
        $step = $tasks->addStep($requester, $task->id, ['description' => 'Collected sources']);
        $completed = $tasks->transition($requester, $task->id, 'complete', ['response' => 'Done']);

        $this->assertSame(Task::STATUS_ACTIVE, $started->status);
        $this->assertSame('Collected sources', $step->description);
        $this->assertSame(Task::STATUS_COMPLETED, $completed->status);
        $this->assertSame(['response' => 'Done'], $completed->result);
    }

    public function test_start_dispatches_agent_runtime_for_assigned_tasks(): void
    {
        Bus::fake();

        $requester = User::factory()->create(['type' => 'human']);
        $this->actingAs($requester);
        $agent = User::factory()->agent()->create();
        $task = Task::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $this->workspace->id,
            'title' => 'Assigned work',
            'type' => Task::TYPE_CUSTOM,
            'status' => Task::STATUS_PENDING,
            'priority' => Task::PRIORITY_NORMAL,
            'requester_id' => $requester->id,
            'agent_id' => $agent->id,
        ]);

        app(ManageTasks::class)->start($requester, $task->id);

        Bus::assertDispatched(ExecuteAgentTaskJob::class);
    }

    public function test_dispatch_failure_returns_claimed_task_to_waiting_state(): void
    {
        $requester = User::factory()->create(['type' => 'human']);
        $this->actingAs($requester);
        $agent = User::factory()->agent()->create();
        $task = Task::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $this->workspace->id,
            'title' => 'Queue insert will fail',
            'type' => Task::TYPE_CUSTOM,
            'status' => Task::STATUS_PENDING,
            'priority' => Task::PRIORITY_NORMAL,
            'requester_id' => $requester->id,
            'agent_id' => $agent->id,
        ]);
        $dispatcher = Mockery::mock(Dispatcher::class);
        $dispatcher->shouldReceive('dispatch')->once()->andThrow(new \RuntimeException('Queue storage unavailable.'));
        app()->instance(Dispatcher::class, $dispatcher);

        try {
            app(ManageTasks::class)->start($requester, $task->id);
            $this->fail('A failed physical dispatch should remain visible to the caller.');
        } catch (\RuntimeException $exception) {
            $this->assertSame('Queue storage unavailable.', $exception->getMessage());
        }

        $this->assertSame(Task::STATUS_PAUSED, $task->fresh()->status);
        $this->assertSame('waiting', $task->agentRun->fresh()->status);
        $this->assertSame('Queue storage unavailable.', $task->agentRun->last_error);
    }

    public function test_list_can_filter_chat_tasks_by_channel(): void
    {
        $requester = User::factory()->create(['type' => 'human']);
        $this->actingAs($requester);
        $agent = User::factory()->agent()->create();
        $keptChannel = Channel::factory()->dm()->create(['workspace_id' => $this->workspace->id]);
        $otherChannel = Channel::factory()->dm()->create(['workspace_id' => $this->workspace->id]);
        $keptChannel->members()->create(['user_id' => $requester->id, 'role' => 'member']);

        Task::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $this->workspace->id,
            'title' => 'Visible chat run',
            'type' => Task::TYPE_CUSTOM,
            'status' => Task::STATUS_PENDING,
            'priority' => Task::PRIORITY_NORMAL,
            'source' => Task::SOURCE_CHAT,
            'requester_id' => $requester->id,
            'agent_id' => $agent->id,
            'channel_id' => $keptChannel->id,
        ]);
        Task::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $this->workspace->id,
            'title' => 'Other chat run',
            'type' => Task::TYPE_CUSTOM,
            'status' => Task::STATUS_PENDING,
            'priority' => Task::PRIORITY_NORMAL,
            'source' => Task::SOURCE_CHAT,
            'requester_id' => $requester->id,
            'agent_id' => $agent->id,
            'channel_id' => $otherChannel->id,
        ]);

        $result = app(ManageTasks::class)->list($requester, [
            'source' => Task::SOURCE_CHAT,
            'channelId' => $keptChannel->id,
        ]);

        $this->assertCount(1, $result['data']);
        $this->assertSame('Visible chat run', $result['data'][0]['title']);
    }

    public function test_step_mutations_do_not_cross_workspace_boundaries(): void
    {
        $otherWorkspace = Workspace::create([
            'name' => 'Other Workspace',
            'slug' => 'other',
        ]);
        $requester = User::factory()->create(['type' => 'human']);
        $this->actingAs($requester);
        $task = Task::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $otherWorkspace->id,
            'title' => 'Other work',
            'type' => Task::TYPE_CUSTOM,
            'status' => Task::STATUS_PENDING,
            'priority' => Task::PRIORITY_NORMAL,
            'requester_id' => $requester->id,
        ]);
        $step = $task->addStep('Other workspace step');

        $this->expectException(ModelNotFoundException::class);

        app(ManageTasks::class)->updateStep($requester, $task->id, $step->id, [
            'description' => 'Should not update',
        ]);
    }
}
