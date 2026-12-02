<?php

namespace Tests\Feature\Api\V1;

use App\Models\AuthorizationLedgerEntry;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceEvent;
use App\Models\WorkspaceInvitation;
use App\Models\WorkspaceMember;
use App\Services\TelegramService;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Illuminate\Testing\TestResponse;
use Mockery\MockInterface;
use PHPUnit\Framework\Attributes\DataProvider;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises the workspace-admin HTTP contract and verifies tenant boundaries at every entry point. */
class WorkspaceAdminContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    private const PREFIX = '/workspaces/{workspace}';

    private User $owner;

    private Workspace $foreign;

    protected function setUp(): void
    {
        parent::setUp();
        $this->owner = User::factory()->create();
        $this->workspace->update(['owner_id' => $this->owner->id]);
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $this->owner->id, 'role' => 'admin']);
        $this->foreign = Workspace::create(['name' => 'Foreign', 'slug' => 'admin-contract-foreign']);
    }

    /** All routes must enter the same authentication and membership guard, including commands. */
    #[DataProvider('operations')]
    public function test_operations_reject_anonymous_and_foreign_workspace_requests(string $method, string $path): void
    {
        $parameters = ['member' => Str::uuid(), 'invitation' => Str::uuid(), 'agent' => Str::uuid(), 'grant' => Str::uuid(), 'disk' => Str::uuid(), 'command' => 'pause-agents'];
        $this->callAdmin($method, $path, 401, parameters: $parameters)->assertJsonPath('code', 'unauthenticated');
        $this->actingAs($this->owner);
        $this->callAdmin($method, $path, 404, parameters: [...$parameters, 'workspace' => $this->foreign->id])
            ->assertExactJson(['message' => 'Not found.', 'code' => 'not_found']);

        if ($method !== 'GET') {
            $this->signInAs('viewer');
            $this->callAdmin($method, $path, 403, parameters: $parameters)->assertJsonPath('code', 'role_read_only');
        }
    }

    public static function operations(): iterable
    {
        yield from [
            ['GET', '/settings'], ['PATCH', '/settings'],
            ['GET', '/settings/workspace'], ['PATCH', '/settings/workspace'],
            ['GET', '/settings/diagnostics'], ['POST', '/settings/commands/{command}'],
            ['GET', '/members'], ['GET', '/members/{member}'], ['PATCH', '/members/{member}'], ['DELETE', '/members/{member}'],
            ['GET', '/invitations'], ['POST', '/invitations'], ['DELETE', '/invitations/{invitation}'],
            ['GET', '/authorization-ledger'], ['GET', '/authorization-ledger/integrity'],
            ['GET', '/agents/{agent}/policy-grants'], ['POST', '/agents/{agent}/policy-grants'],
            ['GET', '/agents/{agent}/policy-grants/{grant}'], ['DELETE', '/agents/{agent}/policy-grants/{grant}'],
            ['GET', '/storage-disks'], ['POST', '/storage-disks'], ['GET', '/storage-disks/{disk}'],
            ['PATCH', '/storage-disks/{disk}'], ['DELETE', '/storage-disks/{disk}'],
            ['POST', '/storage-disks/{disk}/test-connection'], ['POST', '/storage-disks/{disk}/make-default'],
            ['GET', '/storage-disks/{disk}/configuration'],
        ];
    }

    public function test_legacy_settings_redirect_preserves_query_bytes_and_checks_admin_access(): void
    {
        config(['app.spa_base_path' => '/next']);
        $path = '/w/'.$this->workspace->slug.'/settings?section=storage&tag=a&tag=b';

        $this->signInAs('member');
        $this->get($path)->assertForbidden();

        $this->actingAsOwner();
        $this->get($path)->assertRedirect('/next'.$path);
        $this->get($path, ['X-Inertia' => 'true', 'X-Inertia-Version' => 'stale-asset-version'])->assertStatus(409)
            ->assertHeader('X-Inertia-Location', '/next'.$path);
    }

    public function test_settings_merge_partial_patches_and_round_trip_legacy_policy_values(): void
    {
        $this->signInAs('member');
        $this->callAdmin('GET', '/settings', 403);
        $this->callAdmin('PATCH', '/settings', 403, ['organization' => ['org_name' => 'Blocked']]);
        $this->actingAsOwner();

        $initial = $this->callAdmin('GET', '/settings', 200)->assertJsonMissingPath('memory');
        $this->assertContains('direct', $initial->json('web_providers.fetch'));
        $this->callAdmin('PATCH', '/settings', 422, [
            'agents' => ['auto_spawn' => 'false'],
            'organization' => ['org_timezone' => 'not-a-timezone'],
        ])->assertJsonValidationErrors(['agents.auto_spawn', 'organization.org_timezone']);
        $this->callAdmin('PATCH', '/settings', 200, [
            'organization' => ['org_name' => 'Acme', 'org_email' => 'workspace@example.test'],
            'web' => ['web_country' => 'BE'],
            'policies' => ['action_policies' => [
                ['id' => 'test-policy', 'name' => 'Test policy', 'pattern' => 'read:*', 'level' => 'require_approval', 'cost_threshold' => 3],
            ]],
        ])->assertJsonPath('organization.org_name', 'Acme')->assertJsonPath('policies.action_policies.0.cost_threshold', 3);
        $this->callAdmin('PATCH', '/settings', 200, [
            'organization' => ['org_email' => null],
            'web' => ['web_country' => null],
        ])->assertJsonPath('organization.org_email', '')->assertJsonPath('web.web_country', null)
            ->assertJsonPath('organization.org_name', 'Acme');
        $this->callAdmin('GET', '/settings', 200)->assertJsonPath('organization.org_name', 'Acme')
            ->assertJsonPath('organization.org_timezone', $initial->json('organization.org_timezone'));
    }

    public function test_workspace_preset_is_audited_and_null_restores_the_default(): void
    {
        $this->actingAsOwner();
        $path = '/settings/workspace';
        $this->callAdmin('GET', $path, 200)->assertJsonPath('governance_preset', null);
        $this->callAdmin('PATCH', $path, 422, ['governance_preset' => 'invalid'])->assertJsonValidationErrors(['governance_preset']);
        $this->callAdmin('PATCH', $path, 409, ['slug' => $this->foreign->slug])->assertJsonPath('code', 'conflict');
        $this->callAdmin('PATCH', $path, 200, ['name' => 'Renamed', 'governance_preset' => 'company'])
            ->assertJsonPath('name', 'Renamed')->assertJsonPath('preset', 'company')->assertJsonPath('governance_preset', 'company');
        $this->callAdmin('PATCH', $path, 200, ['governance_preset' => null])->assertJsonPath('preset', 'personal')
            ->assertJsonPath('governance_preset', null);
        $this->assertSame(2, WorkspaceEvent::where('workspace_id', $this->workspace->id)->where('type', 'workspace.governance_preset_changed')->count());
    }

    public function test_diagnostics_and_commands_respect_the_owner_boundary_and_audit_execution(): void
    {
        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id, 'status' => 'idle']);
        $foreign = User::factory()->agent()->create(['workspace_id' => $this->foreign->id, 'status' => 'idle']);
        $this->signInAs('admin');
        $this->callAdmin('GET', '/settings/diagnostics', 200)->assertJsonPath('logs_scope', 'hidden')->assertJsonPath('logs', []);
        $command = '/settings/commands/{command}';
        $this->callAdmin('POST', $command, 403, parameters: ['command' => 'clear-conversation-summaries']);
        $this->callAdmin('POST', $command, 200, parameters: ['command' => 'pause-agents']);
        $this->assertSame('paused', $agent->fresh()->status);
        $this->assertSame('idle', $foreign->fresh()->status);
        $this->callAdmin('POST', $command, 200, parameters: ['command' => 'resume-agents']);
        $this->assertSame('idle', $agent->fresh()->status);
        $this->mock(TelegramService::class, function (MockInterface $telegram): void {
            $telegram->shouldReceive('isConfigured')->once()->andReturn(true);
            $telegram->shouldReceive('getMe')->once()->andThrow(new \RuntimeException('Fixture credential in a request URL'));
        });
        $this->callAdmin('POST', $command, 422, parameters: ['command' => 'test-telegram'])
            ->assertJsonPath('message', 'Telegram connection test failed.');
        $this->actingAsOwner();
        $this->callAdmin('POST', $command, 404, parameters: ['command' => 'unknown']);
        $this->callAdmin('POST', $command, 200, parameters: ['command' => 'clear-conversation-summaries']);
        $this->assertDatabaseHas('authorization_ledger_entries', [
            'workspace_id' => $this->workspace->id, 'action' => 'settings.command.clear_conversation_summaries',
            'kind' => 'security_change',
        ]);
    }

    public function test_roster_cursor_and_role_changes_preserve_tenant_and_owner_rules(): void
    {
        $collaborator = $this->signInAs('member');
        $membership = WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $collaborator->id)->firstOrFail();
        $outside = WorkspaceMember::create(['workspace_id' => $this->foreign->id, 'user_id' => $collaborator->id, 'role' => 'admin']);
        $parameters = ['member' => $membership->id];
        $this->assertPages('/members');
        $this->callAdmin('GET', '/members/{member}', 200, parameters: $parameters)->assertJsonPath('user_id', $collaborator->id);
        $this->callAdmin('PATCH', '/members/{member}', 403, ['role' => 'admin'], $parameters);
        $this->callAdmin('GET', '/members/{member}', 404, parameters: ['member' => $outside->id]);

        $this->actingAsOwner();
        $this->callAdmin('PATCH', '/members/{member}', 422, ['role' => 'owner'], $parameters)->assertJsonValidationErrors('role');
        $this->callAdmin('PATCH', '/members/{member}', 200, ['role' => 'viewer'], $parameters)->assertJsonPath('role', 'viewer');
        $ownerMembership = WorkspaceMember::where('workspace_id', $this->workspace->id)->where('user_id', $this->owner->id)->firstOrFail();
        $this->callAdmin('DELETE', '/members/{member}', 403, parameters: ['member' => $ownerMembership->id])->assertJsonPath('code', 'owner_protected');
        $this->callAdmin('DELETE', '/members/{member}', 204, parameters: $parameters);
    }

    public function test_invitations_issue_a_directed_link_and_revoke_only_in_the_current_workspace(): void
    {
        $this->signInAs('member');
        $input = ['email' => 'invitee@example.test', 'role' => 'approver'];
        $this->callAdmin('GET', '/invitations', 403);
        $this->callAdmin('POST', '/invitations', 403, $input);
        $this->actingAsOwner();
        $this->callAdmin('POST', '/invitations', 422, ['email' => 'invalid', 'role' => 'owner'])
            ->assertJsonValidationErrors(['email', 'role']);
        $this->callAdmin('POST', '/invitations', 422, $input, key: '')->assertJsonValidationErrors('idempotency_key');
        $invitation = $this->callAdmin('POST', '/invitations', 201, $input, key: 'invite-replay')->assertJsonPath('role', 'approver');
        $this->callAdmin('POST', '/invitations', 201, array_reverse($input, true), key: 'invite-replay')->assertExactJson($invitation->json());
        $this->callAdmin('POST', '/invitations', 409, ['email' => 'different@example.test'], key: 'invite-replay');
        $this->callAdmin('POST', '/invitations', 409, ['email' => strtoupper($input['email'])]);
        $this->callAdmin('POST', '/invitations', 201, ['email' => 'second@example.test']);
        $this->assertPages('/invitations');
        $this->callAdmin('GET', '/invitations', 200)->assertJsonMissingPath('data.0.acceptance_url')->assertJsonMissingPath('data.0.token');
        $row = WorkspaceInvitation::query()->findOrFail($invitation->json('id'));
        $this->assertStringEndsWith('/invite/'.$row->token, $invitation->json('acceptance_url'));
        foreach (DB::table('work_request_replays')->pluck('body') as $receipt) {
            $this->assertStringNotContainsString($row->token, $receipt);
        }
        $foreign = $row->replicate();
        $foreign->forceFill(['token' => Str::random(64), 'workspace_id' => $this->foreign->id])->save();
        $this->callAdmin('DELETE', '/invitations/{invitation}', 404, parameters: ['invitation' => $foreign->id]);
        $this->callAdmin('DELETE', '/invitations/{invitation}', 204, parameters: ['invitation' => $row->id]);
        $this->getJson('/api/v1/invitations/'.$row->token)->assertNotFound();
    }

    public function test_ledger_filters_and_integrity_checks_use_audit_read(): void
    {
        $this->signInAs('member');
        $this->callAdmin('GET', '/authorization-ledger', 403);
        $this->callAdmin('GET', '/authorization-ledger/integrity', 403);
        $this->actingAsOwner();
        $this->callAdmin('PATCH', '/settings', 200, ['organization' => ['org_name' => 'First']]);
        $this->callAdmin('PATCH', '/settings', 200, ['organization' => ['org_name' => 'Second']]);
        $this->callAdmin('GET', '/authorization-ledger', 422, query: '?since=yesterday')->assertJsonValidationErrors('since');
        $filter = ['action' => 'settings.*', 'kind' => 'decision', 'since' => now()->subMinute()->utc()->toISOString()];
        $this->assertPages('/authorization-ledger', filters: $filter);
        $this->callAdmin('GET', '/authorization-ledger/integrity', 200)->assertJsonPath('ok', true);
    }

    public function test_grants_are_tenant_scoped_audited_and_revocation_preserves_history(): void
    {
        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $outsider = User::factory()->agent()->create(['workspace_id' => $this->foreign->id]);
        $collection = '/agents/{agent}/policy-grants';
        $route = $collection.'/{grant}';
        $parameters = ['agent' => $agent->id];
        $input = ['scope' => 'once', 'tool_slug' => 'update_doc'];
        $this->signInAs('member');
        $this->callAdmin('POST', $collection, 403, $input, $parameters);
        $this->actingAsOwner();
        $this->callAdmin('GET', $collection, 404, parameters: ['agent' => $outsider->id]);
        $this->callAdmin('POST', $collection, 422, ['scope' => 'run', 'tool_slug' => 'update_*'], $parameters)
            ->assertJsonValidationErrors(['run_id', 'tool_slug']);
        $this->callAdmin('POST', $collection, 404, ['scope' => 'task', 'tool_slug' => 'update_doc', 'task_id' => (string) Str::uuid()], $parameters);
        $grant = $this->callAdmin('POST', $collection, 201, $input, $parameters, key: 'grant-replay');
        $this->callAdmin('POST', $collection, 201, $input, $parameters, key: 'grant-replay')->assertExactJson($grant->json());
        $parameters['grant'] = $grant->json('id');
        $this->callAdmin('POST', $collection, 201, ['scope' => 'always', 'tool_slug' => 'read_doc'], $parameters);
        $this->assertPages($collection, $parameters);
        $this->callAdmin('GET', $route, 200, parameters: $parameters)->assertJsonPath('revoked_at', null);
        $this->callAdmin('DELETE', $route, 204, parameters: $parameters);
        $revoked = $this->callAdmin('GET', $route, 200, parameters: $parameters)->json('revoked_at');
        $this->assertNotNull($revoked);
        $this->callAdmin('DELETE', $route, 204, parameters: $parameters);
        $this->callAdmin('GET', $route, 200, parameters: $parameters)->assertJsonPath('revoked_at', $revoked);
        $this->assertSame(1, AuthorizationLedgerEntry::where('action', 'policy_grant.revoke')->count());
    }

    public function test_storage_disks_keep_credentials_write_only_and_enforce_one_default(): void
    {
        Storage::fake('local');
        $this->signInAs('member');
        $this->callAdmin('GET', '/storage-disks', 200);
        $this->callAdmin('POST', '/storage-disks', 403, ['name' => 'Blocked', 'driver' => 'local']);
        $this->actingAsOwner();
        $this->callAdmin('POST', '/storage-disks', 422, ['name' => 'Bad', 'driver' => 's3']);
        $input = ['name' => 'Local', 'driver' => 'local'];
        $local = $this->callAdmin('POST', '/storage-disks', 201, $input, key: 'disk-replay')->assertJsonPath('is_default', true);
        $this->callAdmin('POST', '/storage-disks', 201, $input, key: 'disk-replay')->assertExactJson($local->json());
        $s3 = $this->callAdmin('POST', '/storage-disks', 201, [
            'name' => 'Remote', 'driver' => 's3',
            'config' => ['key' => 'fixture-access-key', 'secret' => 'fixture-secret-key', 'region' => 'eu-west-1', 'bucket' => 'fixture'],
        ])->assertJsonMissingPath('config');
        $configuration = '/storage-disks/{disk}/configuration';
        $remote = ['disk' => $s3->json('id')];
        $this->callAdmin('GET', $configuration, 200, parameters: $remote)
            ->assertJsonPath('has_key', true)->assertJsonPath('has_secret', true)
            ->assertJsonMissingPath('key')->assertJsonMissingPath('secret');
        $this->assertPages('/storage-disks');

        $localParameters = ['disk' => $local->json('id')];
        $this->callAdmin('POST', '/storage-disks/{disk}/test-connection', 204, parameters: $localParameters);
        $this->callAdmin('DELETE', '/storage-disks/{disk}', 409, parameters: $localParameters);
        $this->callAdmin('PATCH', '/storage-disks/{disk}', 409, ['enabled' => false], $localParameters);
        $this->callAdmin('PATCH', '/storage-disks/{disk}', 422, ['config' => ['driver' => 'local']], $remote);
        $this->callAdmin('PATCH', '/storage-disks/{disk}', 200, ['config' => ['region' => 'eu-west-2']], $remote)
            ->assertJsonMissingPath('config');
        $this->callAdmin('GET', $configuration, 200, parameters: $remote)
            ->assertJsonPath('region', 'eu-west-2')->assertJsonPath('has_secret', true);
        $this->callAdmin('POST', '/storage-disks/{disk}/make-default', 204, parameters: $remote);
        $this->callAdmin('GET', '/storage-disks/{disk}', 200, parameters: $remote)->assertJsonPath('is_default', true);
        $this->callAdmin('GET', '/storage-disks/{disk}', 200, parameters: $localParameters)->assertJsonPath('is_default', false);
        $this->callAdmin('DELETE', '/storage-disks/{disk}', 204, parameters: $localParameters);
        $sftp = $this->callAdmin('POST', '/storage-disks', 201, [
            'name' => 'Secure transfer', 'driver' => 'sftp',
            'config' => ['host' => 'storage.example.test', 'username' => 'fixture', 'root' => '/files', 'port' => '22'],
        ]);
        $sftpParameters = ['disk' => $sftp->json('id')];
        $this->callAdmin('GET', $configuration, 200, parameters: $sftpParameters)
            ->assertJsonPath('root', '/files')->assertJsonPath('port', '22');
        $this->callAdmin('PATCH', '/storage-disks/{disk}', 200, ['config' => ['root' => null]], $sftpParameters);
        $this->callAdmin('GET', $configuration, 200, parameters: $sftpParameters)->assertJsonPath('root', null);

        $this->signInAs('member');
        $this->callAdmin('GET', '/storage-disks/{disk}', 200, parameters: $remote)->assertJsonMissingPath('config');
        $this->callAdmin('GET', $configuration, 403, parameters: $remote);
        $this->callAdmin('GET', $configuration, 404, parameters: ['disk' => (string) Str::uuid()]);
    }

    /** Check cursor validation and stable navigation in both directions for each list. */
    private function assertPages(string $path, array $parameters = [], array $filters = []): void
    {
        $query = fn (array $additional) => '?'.http_build_query($filters + $additional);
        $first = $this->callAdmin('GET', $path, 200, parameters: $parameters, query: $query(['limit' => 1]))
            ->assertJsonCount(1, 'data')->assertJsonPath('meta.prev_cursor', null)->assertJsonPath('meta.has_more', true);
        $second = $this->callAdmin('GET', $path, 200, parameters: $parameters, query: $query(['limit' => 1, 'cursor' => $first->json('meta.next_cursor')]));
        $this->assertNotSame($first->json('data.0.id'), $second->json('data.0.id'));
        $this->callAdmin('GET', $path, 200, parameters: $parameters, query: $query(['limit' => 1, 'cursor' => $second->json('meta.prev_cursor')]))
            ->assertExactJson($first->json());
        $this->callAdmin('GET', $path, 422, parameters: $parameters, query: $query(['cursor' => 'junk']))
            ->assertJsonValidationErrors('cursor');
    }

    private function actingAsOwner(): void
    {
        Auth::forgetGuards();
        $this->actingAs($this->owner, 'web');
    }

    private function signInAs(string $role): User
    {
        $user = User::factory()->create();
        WorkspaceMember::create(['workspace_id' => $this->workspace->id, 'user_id' => $user->id, 'role' => $role]);
        Auth::forgetGuards();
        $this->actingAs($user, 'web');

        return $user;
    }

    private function callAdmin(string $method, string $path, int $status, array $body = [], array $parameters = [], string $query = '', ?string $key = null): TestResponse
    {
        $parameters += ['workspace' => $this->workspace->id];
        $url = preg_replace_callback('/\{(\w+)\}/', fn ($match) => (string) $parameters[$match[1]], self::PREFIX.$path);

        $creation = $method === 'POST' && in_array($path, ['/invitations', '/agents/{agent}/policy-grants', '/storage-disks', '/settings/commands/{command}'], true);
        $headers = $creation && $key !== '' ? ['Idempotency-Key' => $key ?? (string) Str::uuid()] : [];

        return $this->assertOpenApi($this->json($method, '/api/v1'.$url.$query, $body, $headers), $method, self::PREFIX.$path, $status);
    }
}
