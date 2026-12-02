<?php

namespace Tests\Feature;

use App\Domain\Accounts\Application\SpaLinks;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceFile;
use App\Models\WorkspaceMember;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Facades\URL;
use Tests\TestCase;

class SpaCutoverTest extends TestCase
{
    use RefreshDatabase;

    public function test_browser_routes_use_one_static_entry_with_server_namespaces_reserved(): void
    {
        $public = sys_get_temp_dir().'/oc-spa-'.bin2hex(random_bytes(6));
        mkdir($public);
        file_put_contents($public.'/spa.html', '<div id="app"></div>');
        file_put_contents($public.'/telegram.html', '<div id="telegram"></div>');
        $this->app->usePublicPath($public);
        // Upgrades can retain the old example setting in their local env.
        config(['app.spa_base_path' => '/next/']);

        try {
            $this->getJson('/api/v1/client-config')->assertJsonPath('spa_base_path', '/');
            foreach (['/', '/login', '/register', '/forgot-password', '/reset-password/token?email=a%2Bb%40example.test',
                '/verify-email', '/confirm-password', '/setup', '/invite/token', '/create-workspace',
                '/w/example/chat', '/w/example/docs?document=example', '/w/example/profile/person.with.dots'] as $path) {
                $this->get($path)->assertOk()->assertHeader('Content-Type', 'text/html; charset=utf-8');
            }

            foreach (['/api/example', '/app-assets/missing.js', '/missing.css',
                '/broadcasting/missing', '/email/verify/missing', '/sanctum/missing'] as $path) {
                $this->get($path)->assertNotFound();
            }
            $this->get('/telegram/mini-app?panel=settings&target_id=lane-123')
                ->assertOk()->assertHeader('Content-Type', 'text/html; charset=utf-8');
            $this->get('/storage/missing')->assertForbidden();
            $this->head('/w/example/chat')->assertOk();
            $this->post('/login')->assertMethodNotAllowed();
            $this->post('/api/example')->assertNotFound();
        } finally {
            unlink($public.'/spa.html');
            unlink($public.'/telegram.html');
            rmdir($public);
        }
    }

    public function test_retired_mount_permanently_redirects_and_preserves_wire_query(): void
    {
        $this->get('/next')->assertStatus(301)->assertHeader('Location', rtrim(url('/'), '/').'/');
        $this->get('/next/w/test/docs?tag=a%2Bb&tag=a%20b')
            ->assertStatus(301)
            ->assertHeader('Location', url('/w/test/docs').'?tag=a%2Bb&tag=a%20b');
    }

    public function test_saved_telegram_file_links_use_current_membership_and_ignore_selected_workspace(): void
    {
        Storage::fake('local');
        // A saved link can point at a workspace other than the member's first.
        $owner = User::factory()->create();
        $other = Workspace::create(['name' => 'Files workspace', 'slug' => 'files-space', 'owner_id' => $owner->id]);
        $membership = WorkspaceMember::create([
            'workspace_id' => $other->id, 'user_id' => $owner->id, 'role' => 'owner',
        ]);
        $path = 'fixtures/saved-telegram-file.txt';
        Storage::disk('local')->put($path, 'Saved file');
        $file = WorkspaceFile::create([
            'id' => 'saved-telegram-file', 'workspace_id' => $other->id, 'name' => 'saved.txt',
            'storage_disk' => 'local', 'storage_path' => $path, 'owner_id' => $owner->id,
        ]);
        $url = '/api/files/'.$file->id.'/download';

        $this->get($url)->assertRedirect('/login?redirect='.rawurlencode($url));
        $this->actingAs($owner)->withSession(['current_workspace_id' => $this->workspace->id])
            ->get($url)->assertOk()->assertStreamedContent('Saved file');

        $membership->delete();
        $this->get($url)->assertNotFound();
    }

    public function test_signed_email_link_resumes_after_spa_sign_in(): void
    {
        $user = User::factory()->unverified()->create();
        $url = SpaLinks::emailVerification($user);

        $signature = (string) parse_url($url, PHP_URL_QUERY);
        $path = (string) parse_url($url, PHP_URL_PATH);
        $this->assertStringStartsWith('/email/verify/', $path);
        $this->get($url)->assertRedirect('/login?redirect='.rawurlencode($path.'?'.$signature));
        $this->actingAs($user)->get($url)->assertRedirect('/?verified=1');
        $this->assertNotNull($user->fresh()->email_verified_at);
        $this->get($path)->assertForbidden();

        $legacy = URL::temporarySignedRoute('verification.verify', now()->addMinute(), [
            'id' => $user->id,
            'hash' => sha1($user->email),
        ]);
        $this->get($legacy)->assertRedirect('/?verified=1');
    }
}
