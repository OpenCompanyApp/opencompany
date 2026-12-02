<?php

namespace Tests\Feature\Api\V1;

use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Str;
use Tests\TestCase;

/** Old bookmarks keep the same resource identifiers and original query string. */
class WorkSpaRedirectTest extends TestCase
{
    use RefreshDatabase;

    public function test_work_bookmarks_redirect_to_the_configured_spa_mount(): void
    {
        config(['app.spa_base_path' => '/preview']);
        $this->actingAs(User::factory()->create());
        $id = (string) Str::uuid();
        $query = '?filter=high%20priority&tag=one&tag=two';

        foreach (['tasks', 'tasks/analytics', 'tasks/'.$id, 'approvals', 'approvals/'.$id, 'activity'] as $path) {
            $legacy = '/w/'.$this->workspace->slug.'/'.$path.$query;
            $this->get($legacy)->assertStatus(302)->assertHeader('Location', '/preview'.$legacy);
        }
    }
}
