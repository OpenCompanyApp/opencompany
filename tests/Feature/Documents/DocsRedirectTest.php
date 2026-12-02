<?php

namespace Tests\Feature\Documents;

use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Tests\TestCase;

/** Old Docs bookmarks and Inertia calls use the same SPA destination. */
class DocsRedirectTest extends TestCase
{
    use RefreshDatabase;

    public function test_docs_handoff_uses_the_configured_mount_and_preserves_the_raw_query(): void
    {
        $this->actingAs(User::factory()->create());
        config(['app.spa_base_path' => '/client/']);
        $query = 'action=new&tag=a%2Bb&tag=c';
        $old = '/w/'.$this->workspace->slug.'/docs?'.$query;
        $destination = url('/client/w/'.$this->workspace->slug.'/docs').'?'.$query;

        $this->get($old)->assertStatus(302)->assertRedirect($destination);
        $this->get($old, ['X-Inertia' => 'true'])->assertStatus(409)->assertHeader('X-Inertia-Location', $destination);
    }
}
