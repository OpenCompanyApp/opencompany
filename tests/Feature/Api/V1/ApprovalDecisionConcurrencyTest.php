<?php

namespace Tests\Feature\Api\V1;

use App\Models\AgentRunRecord;
use App\Models\ApprovalRequest;
use App\Models\AuthorizationLedgerEntry;
use App\Models\PolicyGrant;
use App\Models\Task;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Database\Events\TransactionBeginning;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Event;
use Illuminate\Support\Str;
use Tests\TestCase;

/** Uses independent database connections to race two authenticated HTTP decisions. */
class ApprovalDecisionConcurrencyTest extends TestCase
{
    public function test_two_decides_contending_for_one_approval_issue_one_grant(): void
    {
        if (! function_exists('pcntl_fork') || DB::getDriverName() !== 'sqlite') {
            $this->markTestSkipped('Requires pcntl and the SQLite backend suite.');
        }

        // A file-backed database gives separate workers committed data to
        // contend for. The rest of the feature suite keeps its in-memory DB.
        $path = tempnam(sys_get_temp_dir(), 'oc-approval-');
        $this->assertNotFalse($path);
        DB::purge('sqlite');
        config(['database.connections.sqlite.database' => $path, 'database.connections.sqlite.busy_timeout' => 10000]);

        try {
            $this->artisan('migrate')->assertSuccessful();
            $this->raceDecisions();
        } finally {
            DB::purge('sqlite');
            unlink($path);
        }
    }

    private function raceDecisions(): void
    {
        $workspace = Workspace::create(['name' => 'Race workspace', 'slug' => 'race-work']);
        $responder = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $workspace->id, 'user_id' => $responder->id, 'role' => 'approver']);
        $this->actingAs($responder);
        $agent = User::factory()->agent()->create(['workspace_id' => $workspace->id]);
        $task = Task::create(['id' => (string) Str::uuid(), 'workspace_id' => $workspace->id, 'requester_id' => $responder->id, 'title' => 'Race task']);
        $run = AgentRunRecord::create([
            'id' => (string) Str::uuid(), 'workspace_id' => $workspace->id,
            'task_id' => $task->id, 'agent_id' => $agent->id, 'kind' => AgentRunRecord::KIND_ASSIGNED_TASK,
        ]);
        $approval = ApprovalRequest::factory()->action()->create([
            'workspace_id' => $workspace->id,
            'requester_id' => $agent->id,
            'tool_execution_context' => [
                'runtime' => ['run_id' => $run->id],
                'pin' => ['tool' => 'scope_tool', 'action_class' => 'external_send', 'digest' => str_repeat('a', 64)],
            ],
        ]);
        $url = "/api/v1/workspaces/{$workspace->id}/approvals/{$approval->id}/decide";
        $body = ['decision' => 'approved', 'scope' => 'run'];

        DB::disconnect();
        $sockets = stream_socket_pair(STREAM_PF_UNIX, STREAM_SOCK_STREAM, STREAM_IPPROTO_IP);
        $this->assertNotFalse($sockets);
        [$parent, $child] = $sockets;
        stream_set_timeout($parent, 15);
        stream_set_timeout($child, 15);
        $pid = pcntl_fork();
        $this->assertGreaterThanOrEqual(0, $pid);

        if ($pid === 0) {
            fclose($parent);
            try {
                if (fgets($child) !== "start\n") {
                    exit(1);
                }
                Event::listen(TransactionBeginning::class, function () use ($child): void {
                    fwrite($child, "deciding\n");
                });
                $response = $this->postJson($url, $body);
                fwrite($child, $response->getStatusCode()."\n");
                exit(0);
            } catch (\Throwable) {
                exit(1);
            }
        }

        fclose($child);
        try {
            DB::beginTransaction();
            Workspace::lockForTransition($workspace->id);
            fwrite($parent, "start\n");
            // The second request has passed its outer HTTP checks and entered
            // the decision transaction while the first holds the workspace.
            $this->assertSame("deciding\n", fgets($parent));
            $this->postJson($url, $body)->assertOk()->assertJsonPath('scope', 'run');
            DB::commit();

            // Skip the nested ledger transaction signal from the second call.
            do {
                $reply = fgets($parent);
            } while ($reply === "deciding\n");
            $this->assertSame("409\n", $reply);
        } finally {
            if (DB::transactionLevel() > 0) {
                DB::rollBack();
            }
            fclose($parent);
            pcntl_waitpid($pid, $childStatus);
        }

        $this->assertSame(0, pcntl_wexitstatus($childStatus));
        $this->assertSame('approved', $approval->fresh()->status);
        $this->assertSame($run->id, PolicyGrant::query()->sole()->run_id);
        $this->assertSame(1, AuthorizationLedgerEntry::query()->where('action', 'policy_grant.issue')->count());
        $this->assertSame(2, AuthorizationLedgerEntry::query()->where('action', 'approval.resolve')->count());
    }
}
