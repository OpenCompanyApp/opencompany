<?php

namespace Tests\Feature\Api\V1;

use App\Http\Middleware\ResolveV1Workspace;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceInvitation;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Facades\Route;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises tenant membership, stable pagination and invitation consumption through v1. */
class WorkspaceContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    protected function setUp(): void
    {
        parent::setUp();
        config(['sanctum.stateful' => ['localhost']]);
        $this->withHeader('Origin', 'http://localhost');
        Storage::fake('public');
    }

    public function test_workspace_list_is_scoped_and_pages_in_both_directions(): void
    {
        $path = '/workspaces';
        $user = User::factory()->create();
        $second = Workspace::create(['name' => 'Second member workspace', 'slug' => 'second']);
        Workspace::create(['name' => 'Foreign workspace', 'slug' => 'foreign']);
        WorkspaceMember::create(['workspace_id' => $second->id, 'user_id' => $user->id, 'role' => 'viewer']);
        $this->actingAs($user);

        $firstPage = $this->assertOpenApi($this->getJson('/api/v1'.$path.'?limit=1'), 'GET', $path, 200)
            ->assertJsonCount(1, 'data')
            ->assertJsonPath('meta.prev_cursor', null)
            ->assertJsonPath('meta.has_more', true);
        $next = $firstPage->json('meta.next_cursor');
        $secondPage = $this->assertOpenApi($this->getJson('/api/v1'.$path.'?limit=1&cursor='.$next), 'GET', $path, 200)
            ->assertJsonCount(1, 'data')
            ->assertJsonPath('meta.next_cursor', null)
            ->assertJsonPath('meta.has_more', false);
        $prev = $secondPage->json('meta.prev_cursor');
        $this->assertEqualsCanonicalizing([$this->workspace->id, $second->id], [
            $firstPage->json('data.0.id'), $secondPage->json('data.0.id'),
        ]);
        $this->assertOpenApi($this->getJson('/api/v1'.$path.'?limit=1&cursor='.$prev), 'GET', $path, 200)
            ->assertExactJson($firstPage->json());

        $this->assertOpenApi($this->getJson('/api/v1'.$path.'?limit=0&cursor=junk'), 'GET', $path, 422)
            ->assertJsonValidationErrors(['limit']);
        $this->assertOpenApi($this->getJson('/api/v1'.$path.'?cursor=junk'), 'GET', $path, 422)
            ->assertJsonValidationErrors(['cursor']);
    }

    public function test_creation_and_workspace_details_ignore_the_legacy_selected_workspace(): void
    {
        $user = User::factory()->create();
        $old = $this->workspace;
        $foreign = Workspace::create(['name' => 'Foreign Workspace', 'slug' => 'foreign']);
        $this->actingAs($user)->withSession(['current_workspace_id' => $old->id]);

        $this->assertOpenApi($this->postJson('/api/v1/workspaces', ['slug' => 'bad slug']), 'POST', '/workspaces', 422)
            ->assertJsonValidationErrors(['slug', 'name']);

        $created = $this->assertOpenApi(
            $this->postJson('/api/v1/workspaces', ['name' => 'New Team', 'icon' => 'ph:building', 'color' => 'cyan']),
            'POST', '/workspaces', 201,
        )->assertJsonPath('slug', 'new-team')->assertSessionHas('current_workspace_id', $old->id);
        $id = $created->json('id');
        $this->assertOpenApi($this->getJson('/api/v1/workspaces/'.$id), 'GET', '/workspaces/{workspace}', 200)
            ->assertJsonPath('owner_id', $user->id)
            ->assertJsonPath('preset', 'personal')
            ->assertSessionHas('current_workspace_id', $old->id);
        $this->assertOpenApi($this->postJson('/api/v1/workspaces', ['name' => 'New Team']), 'POST', '/workspaces', 409)
            ->assertJsonPath('code', 'conflict');

        foreach ([$foreign->id, Str::uuid()->toString(), $old->slug] as $unreachable) {
            $this->assertOpenApi(
                $this->getJson('/api/v1/workspaces/'.$unreachable, ['X-Workspace-Id' => $old->id]),
                'GET', '/workspaces/{workspace}', 404,
            )->assertExactJson(['message' => 'Not found.', 'code' => 'not_found']);
        }
    }

    public function test_workspace_authentication_verification_and_viewer_write_guard(): void
    {
        $id = $this->workspace->id;
        $this->assertOpenApi($this->get('/api/v1/workspaces/'.$id), 'GET', '/workspaces/{workspace}', 401);
        $unverified = User::factory()->unverified()->create();
        $this->actingAs($unverified);
        $this->assertOpenApi($this->postJson('/api/v1/workspaces', ['name' => 'Blocked']), 'POST', '/workspaces', 403)
            ->assertJsonPath('code', 'email_verification_required');

        WorkspaceMember::where('workspace_id', $id)->where('user_id', $unverified->id)->update(['role' => 'viewer']);
        $this->assertOpenApi($this->getJson('/api/v1/workspaces/'.$id), 'GET', '/workspaces/{workspace}', 200);

        // Area files inherit this middleware. Use a test-only mutation so M1
        // does not add a real out-of-scope tenant mutation to the contract.
        Route::middleware(['api', 'auth:sanctum', ResolveV1Workspace::class, 'workspace.writer'])
            ->post('api/v1/workspaces/{workspace}/write-probe', fn () => response()->noContent());
        $this->postJson('/api/v1/workspaces/'.$id.'/write-probe')->assertForbidden()->assertJsonPath('code', 'role_read_only');
    }

    public function test_guest_claims_an_active_invitation_once(): void
    {
        $invitation = $this->invitation();
        $url = '/api/v1/invitations/'.$invitation->token;
        $this->assertOpenApi($this->getJson($url), 'GET', '/invitations/{token}', 200)
            ->assertJsonPath('workspace.id', $invitation->workspace_id)
            ->assertJsonPath('email', $invitation->email)
            ->assertJsonPath('role', 'member');
        $this->assertOpenApi($this->postJson($url.'/accept'), 'POST', '/invitations/{token}/accept', 422)
            ->assertJsonValidationErrors(['name', 'password']);

        $this->assertOpenApi($this->postJson($url.'/accept', [
            'name' => 'Invited User', 'password' => 'invite-password', 'password_confirmation' => 'invite-password',
        ]), 'POST', '/invitations/{token}/accept', 200)
            ->assertJsonPath('me.user.email', $invitation->email)
            ->assertJsonPath('me.memberships.0.role', 'member')
            ->assertSessionMissing('current_workspace_id');
        $this->assertTrue(User::where('email', $invitation->email)->firstOrFail()->hasVerifiedEmail());

        $this->assertOpenApi($this->getJson($url), 'GET', '/invitations/{token}', 404)->assertJsonPath('code', 'not_found');
        $this->assertOpenApi($this->postJson($url.'/accept'), 'POST', '/invitations/{token}/accept', 404);
    }

    public function test_signed_in_invitee_must_match_email_and_expired_links_stay_hidden(): void
    {
        $invitee = User::factory()->create();
        $invitation = $this->invitation($invitee->email);
        $url = '/api/v1/invitations/'.$invitation->token;
        $this->assertOpenApi($this->postJson($url.'/accept', [
            'name' => 'Guest', 'password' => 'invite-password', 'password_confirmation' => 'invite-password',
        ]), 'POST', '/invitations/{token}/accept', 409)->assertJsonPath('code', 'conflict');

        $this->actingAs(User::factory()->create());
        $this->assertOpenApi($this->postJson($url.'/accept'), 'POST', '/invitations/{token}/accept', 403)->assertJsonPath('code', 'forbidden');

        Auth::forgetGuards();
        $this->actingAs($invitee, 'web');
        $this->assertOpenApi($this->postJson($url.'/accept'), 'POST', '/invitations/{token}/accept', 200)
            ->assertJsonPath('me.memberships.0.role', 'admin');

        $expired = $this->invitation();
        $expired->forceFill(['created_at' => now()->subDays(8)])->save();
        $this->assertOpenApi($this->getJson('/api/v1/invitations/'.$expired->token), 'GET', '/invitations/{token}', 404);
    }

    public function test_unsupported_method_preserves_allow_and_legacy_errors_keep_their_shape(): void
    {
        $this->post('/api/v1/client-config')->assertStatus(405)->assertHeader('Allow')->assertJsonPath('code', 'method_not_allowed');
        $this->getJson('/api/missing')->assertNotFound()->assertJsonMissingPath('code');
    }

    private function invitation(string $email = 'invitee@example.test'): WorkspaceInvitation
    {
        return WorkspaceInvitation::create([
            'workspace_id' => $this->workspace->id, 'email' => $email, 'role' => 'member',
            'inviter_id' => User::factory()->create()->id, 'token' => Str::random(64),
        ]);
    }
}
