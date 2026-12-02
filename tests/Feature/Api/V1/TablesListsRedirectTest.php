<?php

namespace Tests\Feature\Api\V1;

use App\Http\Middleware\HandleInertiaRequests;
use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Http\Request;
use Tests\TestCase;

/** Keeps pre-cutover bookmarks and links usable in both workspace clients. */
final class TablesListsRedirectTest extends TestCase
{
    use RefreshDatabase;

    public function test_legacy_urls_redirect_to_the_configured_spa_and_keep_query_strings(): void
    {
        config(['app.spa_base_path' => '/next']);
        $this->actingAs(User::factory()->create());
        $slug = $this->workspace->slug;
        $version = app(HandleInertiaRequests::class)->version(Request::create('/'));

        foreach (['tables', 'tables/table-id', 'lists'] as $path) {
            $legacy = "/w/{$slug}/{$path}?search=A%20B&state=live";
            $spa = '/next'.$legacy;
            $this->get($legacy)->assertStatus(302)->assertHeader('Location', $spa);
            $this->get($legacy, ['X-Inertia' => 'true', 'X-Inertia-Version' => $version ?? ''])
                ->assertStatus(409)->assertHeader('X-Inertia-Location', $spa);
        }
    }
}
