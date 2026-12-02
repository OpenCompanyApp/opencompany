<?php

namespace Tests\Feature;

use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Tests\TestCase;

/**
 * Protects the authenticated landing contract after the Dashboard page was
 * deleted (docs/PRODUCT_DIRECTION.md "Nuclear decisions"): chat is the
 * workspace home, and the legacy workspace root and /dashboard URLs must keep
 * redirecting there so bookmarks never 404.
 */
class WorkspaceLandingRedirectTest extends TestCase
{
    use RefreshDatabase;

    public function test_root_redirects_authenticated_member_to_workspace_chat(): void
    {
        $user = User::factory()->create(['type' => 'human']);

        $this->actingAs($user)
            ->get('/')
            ->assertRedirect("/next/w/{$this->workspace->slug}/chat");
    }

    public function test_legacy_workspace_root_and_dashboard_urls_redirect_to_chat(): void
    {
        $user = User::factory()->create(['type' => 'human']);
        $slug = $this->workspace->slug;

        // Old bookmarks: the bare workspace root used to render the Dashboard page.
        $this->actingAs($user)
            ->get("/w/{$slug}")
            ->assertRedirect("/next/w/{$slug}/chat");

        $this->actingAs($user)
            ->get("/w/{$slug}/dashboard")
            ->assertRedirect("/next/w/{$slug}/chat");
    }

    public function test_workload_page_is_gone(): void
    {
        $user = User::factory()->create(['type' => 'human']);

        $this->actingAs($user)
            ->get("/w/{$this->workspace->slug}/workload")
            ->assertNotFound();
    }

    public function test_legacy_messages_urls_redirect_to_chat(): void
    {
        $user = User::factory()->create(['type' => 'human']);
        $recipient = User::factory()->create(['type' => 'human']);
        $slug = $this->workspace->slug;

        // The standalone Messages pages are gone, but DM bookmarks still select their recipient in Chat.
        $this->actingAs($user)
            ->get("/w/{$slug}/messages")
            ->assertRedirect("/next/w/{$slug}/chat");

        $this->actingAs($user)
            ->get("/w/{$slug}/messages/{$recipient->id}")
            ->assertRedirect("/next/w/{$slug}/chat?dm={$recipient->id}");
    }

    public function test_messages_bookmark_uses_the_configured_spa_mount_and_its_path_recipient(): void
    {
        $user = User::factory()->create(['type' => 'human']);
        $slug = $this->workspace->slug;
        config(['app.spa_base_path' => '/client/']);

        // Legacy recipient paths are authoritative and retain unrelated bookmark parameters.
        $this->actingAs($user)
            ->get("/w/{$slug}/messages/legacy-peer?channel=other&dm=other&from=a%2Bb")
            ->assertRedirect("/client/w/{$slug}/chat?dm=legacy-peer&from=a%2Bb");
    }
}
