<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Authorization\Application\ApprovalResolutionPolicy;
use App\Domain\Authorization\Application\ManagePolicyGrants;
use App\Domain\Authorization\Application\PolicyGrantService;
use App\Models\AgentRunRecord;
use App\Models\ApprovalRequest;
use App\Models\AuthorizationLedgerEntry;
use App\Models\Channel;
use App\Models\PolicyGrant;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Str;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises the scoped decision contract and checks its committed effects. */
class ApprovalDecisionContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PATH = '/workspaces/{workspace}/approvals/{approval}/decide';

    public static function sharedCases(): iterable
    {
        $path = __DIR__.'/../../../conformance/api-v1/work/approval-decide.json';
        foreach (json_decode(file_get_contents($path), true, flags: JSON_THROW_ON_ERROR) as $case) {
            yield $case['name'] => [$case];
        }
    }

    #[DataProvider('sharedCases')]
    public function test_shared_decision_case(array $case): void
    {
        $responder = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $responder->id, 'role' => 'approver']);
        $this->actingAs($responder);
        [$approval, $run, $agent] = $this->fixture($case['fixture'], $responder);
        $url = $this->url($approval);
        $response = $this->assertOpenApi($this->postJson($url, $case['body']), 'POST', self::PATH, $case['status']);

        $decisions = AuthorizationLedgerEntry::query()->where('action', 'approval.resolve')->where('resource_id', $approval->id);
        $this->assertSame((int) $case['audit'], $decisions->count());
        if ($case['status'] !== 200) {
            $response->assertJsonPath('code', $case['code'])
                ->assertJsonPath('errors.'.$case['field'], [$case['message']]);
            $this->assertSame('pending', $approval->fresh()->status);
            $this->assertSame(0, PolicyGrant::query()->count());
            $this->assertSame(0, AuthorizationLedgerEntry::query()->where('action', 'policy_grant.issue')->count());

            return;
        }

        $scope = $case['scope'];
        $response->assertJsonPath('scope', $scope)->assertJsonPath('status', 'approved')
            ->assertJsonPath('responder_id', $responder->id)->assertJsonMissingPath('tool_execution_context');
        $this->postJson($url, $case['body'])->assertConflict();
        $this->assertSame(2, $decisions->count());
        if (! $case['grant']) {
            $this->assertSame(0, PolicyGrant::query()->count());

            return;
        }

        $this->assertSame($scope, $approval->fresh()->tool_execution_context['decision_scope']);
        $grant = PolicyGrant::query()->sole();
        $this->assertSame($scope, $grant->scope);
        $this->assertSame($this->workspace->id, $grant->workspace_id);
        $this->assertSame($agent->id, $grant->agent_id);
        $this->assertSame($responder->id, $grant->granted_by_id);
        $this->assertSame('scope_tool', $grant->tool_slug);
        $this->assertSame(str_repeat('a', 64), $grant->exact_call);
        $this->assertSame($scope === 'run' ? $run->id : null, $grant->run_id);
        $this->assertSame($scope === 'task' ? $run->task_id : null, $grant->task_id);
        $this->assertSame($case['body']['expires_at'] ?? null, $grant->expires_at?->utc()->format('Y-m-d\TH:i:s\Z'));
        $this->assertSame('Approval '.$approval->id, $grant->reason);
        $change = AuthorizationLedgerEntry::query()->where('action', 'policy_grant.issue')->sole();
        $this->assertSame($grant->id, $change->resource_id);
        $this->assertEquals(['approval_id' => $approval->id, 'agent_id' => $agent->id, 'tool_slug' => 'scope_tool', 'scope' => $scope], $change->details);
        // A deployment using the older slug-only runtime cannot widen this to
        // every invocation of the same tool.
        $this->assertFalse(app(PolicyGrantService::class)->covers($agent, 'scope_tool'));
    }

    public function test_visibility_and_policy_precede_status_and_scope(): void
    {
        $member = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $member->id, 'role' => 'member']);
        $this->actingAs($member);
        [$approval] = $this->fixture('legacy', $member);
        $approval->update(['status' => 'rejected']);
        $body = ['decision' => 'approved', 'scope' => 'run'];

        $private = Channel::factory()->create(['workspace_id' => $this->workspace->id, 'type' => 'dm']);
        $approval->update(['channel_id' => $private->id]);
        $this->postJson($this->url($approval), $body)->assertNotFound();
        $attempts = AuthorizationLedgerEntry::query()->where('action', 'approval.resolve')->where('resource_id', $approval->id);
        $this->assertSame(0, $attempts->count());

        $approval->update(['channel_id' => null]);
        $this->postJson($this->url($approval), $body)->assertForbidden()
            ->assertJsonPath('code', ApprovalResolutionPolicy::DENY_ROLE);
        $this->assertSame('deny', $attempts->sole()->effect);

        $this->actingAs(User::factory()->create());
        $this->postJson($this->url($approval), $body)->assertConflict();
        $this->assertSame(2, $attempts->count());
    }

    public function test_grant_failure_rolls_back_the_claim(): void
    {
        $responder = User::factory()->create();
        $this->actingAs($responder);
        [$approval] = $this->fixture('pinned', $responder);
        $this->mock(ManagePolicyGrants::class)->shouldReceive('issue')->once()
            ->andThrow(new \RuntimeException('Grant storage unavailable.'));

        $this->postJson($this->url($approval), ['decision' => 'approved', 'scope' => 'run'])->assertInternalServerError();
        $approval->refresh();
        $this->assertSame('pending', $approval->status);
        $this->assertNull($approval->responded_by_id);
        $this->assertArrayNotHasKey('decision_scope', $approval->tool_execution_context);
        $this->assertSame(0, PolicyGrant::query()->count());
    }

    /** @return array{ApprovalRequest, AgentRunRecord, User} */
    private function fixture(string $variant, User $responder): array
    {
        $runWorkspace = $variant === 'foreign_run' ? Workspace::create(['name' => 'Other', 'slug' => 'other']) : $this->workspace;
        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $runAgent = in_array($variant, ['other_agent', 'foreign_run'], true)
            ? User::factory()->agent()->create(['workspace_id' => $runWorkspace->id])
            : $agent;
        $task = Task::create(['id' => (string) Str::uuid(), 'workspace_id' => $runWorkspace->id, 'requester_id' => $responder->id, 'title' => 'Review scope']);
        $run = AgentRunRecord::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $runWorkspace->id,
            'task_id' => $task->id,
            'agent_id' => $runAgent->id,
            'channel_id' => $variant === 'other_channel' ? Channel::factory()->create(['workspace_id' => $runWorkspace->id])->id : null,
            'kind' => AgentRunRecord::KIND_ASSIGNED_TASK,
        ]);

        $context = $variant === 'legacy' ? null : [
            'runtime' => ['run_id' => match ($variant) {
                'missing_run' => (string) Str::uuid(),
                'invalid_run' => 'not-a-uuid',
                default => $run->id,
            }],
            'pin' => [
                'tool' => $variant === 'invalid_tool' ? 'scope.tool' : 'scope_tool',
                'digest' => str_repeat($variant === 'invalid_digest' ? 'A' : 'a', 64),
                'action_class' => match ($variant) {
                    'floor' => 'floor',
                    'unknown_class' => 'unrecognized',
                    'purge_class' => 'purge',
                    'exposure_class' => 'exposure_widening',
                    'structural_class' => 'structural',
                    default => 'external_send',
                },
            ],
        ];

        return [ApprovalRequest::factory()->create([
            'workspace_id' => $this->workspace->id,
            'requester_id' => $agent->id,
            'channel_id' => null,
            'type' => 'action',
            'status' => 'pending',
            'tool_execution_context' => $context,
        ]), $run, $agent];
    }

    private function url(ApprovalRequest $approval): string
    {
        return '/api/v1'.strtr(self::PATH, ['{workspace}' => $this->workspace->id, '{approval}' => $approval->id]);
    }
}
