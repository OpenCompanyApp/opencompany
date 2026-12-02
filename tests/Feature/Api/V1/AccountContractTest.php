<?php

namespace Tests\Feature\Api\V1;

use App\Domain\Accounts\Application\SpaLinks;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Auth\Notifications\ResetPassword;
use Illuminate\Auth\Notifications\VerifyEmail;
use Illuminate\Foundation\Http\Middleware\ValidateCsrfToken;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Facades\Hash;
use Illuminate\Support\Facades\Notification;
use Illuminate\Support\Facades\Password;
use Illuminate\Support\Facades\Storage;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Covers public boot and the shared browser account lifecycle through v1. */
class AccountContractTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    protected function setUp(): void
    {
        parent::setUp();
        config(['sanctum.stateful' => ['localhost'], 'app.spa_base_path' => '/preview']);
        $this->withHeader('Origin', 'http://localhost');
        Storage::fake('public');
        Notification::fake();
    }

    public function test_client_boot_and_setup_state_are_public(): void
    {
        $this->assertOpenApi($this->get('/api/v1/client-config'), 'GET', '/client-config', 200)
            ->assertJsonPath('auth.setup_required', true)
            ->assertJsonPath('auth.registration_open', false)
            ->assertJsonPath('realtime', null)
            ->assertJsonPath('spa_base_path', '/preview');

        config(['broadcasting.default' => 'reverb', 'broadcasting.connections.reverb.key' => 'test-key']);
        $this->assertOpenApi($this->get('/api/v1/client-config'), 'GET', '/client-config', 200)
            ->assertJsonPath('realtime.driver', 'reverb')
            ->assertJsonPath('realtime.auth_endpoint', '/api/v1/realtime/auth');
        $this->assertOpenApi($this->get('/api/v1/setup'), 'GET', '/setup', 200)->assertExactJson(['required' => true]);
        $this->assertOpenApi($this->get('/api/v1/me'), 'GET', '/me', 401)->assertJsonPath('code', 'unauthenticated');
    }

    public function test_cookie_bootstrap_and_csrf_protected_login_and_logout(): void
    {
        $user = User::factory()->create();
        // Exercise the real check even though Laravel normally skips CSRF in tests.
        $this->app->bind(ValidateCsrfToken::class, fn ($app) => new class($app, $app['encrypter']) extends ValidateCsrfToken
        {
            protected function runningUnitTests(): bool
            {
                return false;
            }
        });

        $bootstrap = $this->assertOpenApi($this->get('/api/v1/auth/csrf'), 'GET', '/auth/csrf', 204)
            ->assertCookie('XSRF-TOKEN');
        $cookie = $bootstrap->getCookie(config('session.cookie'), decrypt: false)->getValue();
        $token = $bootstrap->getCookie('XSRF-TOKEN', decrypt: false)->getValue();
        $this->withCredentials()->withUnencryptedCookie(config('session.cookie'), $cookie);

        $credentials = ['email' => $user->email, 'password' => 'password', 'remember' => true];
        $this->assertOpenApi($this->postJson('/api/v1/auth/login', $credentials), 'POST', '/auth/login', 419)
            ->assertJsonPath('code', 'csrf_mismatch');

        $login = $this->assertOpenApi(
            $this->postJson('/api/v1/auth/login', $credentials, ['X-XSRF-TOKEN' => $token]), 'POST', '/auth/login', 200,
        )->assertJsonPath('user.id', $user->id);
        $newCookie = $login->getCookie(config('session.cookie'), decrypt: false)->getValue();
        $this->assertNotSame($cookie, $newCookie);

        $this->forgetAuth();
        $this->withUnencryptedCookie(config('session.cookie'), $newCookie);
        $this->assertOpenApi($this->getJson('/api/v1/me'), 'GET', '/me', 200)->assertJsonPath('user.id', $user->id);
        $this->assertOpenApi($this->postJson('/api/v1/auth/logout', [], [
            'X-XSRF-TOKEN' => $login->getCookie('XSRF-TOKEN', decrypt: false)->getValue(),
        ]), 'POST', '/auth/logout', 204);
        $this->assertGuest('web');

        $this->forgetAuth();
        $this->assertOpenApi($this->getJson('/api/v1/me'), 'GET', '/me', 401);
    }

    public function test_login_validates_and_throttles_invalid_credentials(): void
    {
        $path = '/auth/login';
        $this->assertOpenApi($this->postJson('/api/v1'.$path, ['remember' => 1]), 'POST', $path, 422)
            ->assertJsonPath('code', 'validation_failed')->assertJsonValidationErrors(['email', 'password', 'remember']);

        $user = User::factory()->create();
        for ($attempt = 0; $attempt < 5; $attempt++) {
            $this->assertOpenApi($this->postJson('/api/v1'.$path, ['email' => $user->email, 'password' => 'wrong']), 'POST', $path, 422)
                ->assertJsonPath('code', 'invalid_credentials');
        }
        $this->assertOpenApi($this->postJson('/api/v1'.$path, ['email' => $user->email, 'password' => 'password']), 'POST', $path, 429)
            ->assertJsonPath('code', 'rate_limited')->assertHeader('Retry-After');
        $this->assertGuest();
    }

    public function test_registration_respects_installation_state_and_sends_a_signed_link(): void
    {
        $path = '/auth/register';
        $this->assertOpenApi($this->postJson('/api/v1'.$path, ['_setup' => true]), 'POST', $path, 403)
            ->assertJsonPath('code', 'registration_closed');

        Workspace::query()->delete();
        $this->assertOpenApi($this->postJson('/api/v1'.$path), 'POST', $path, 422)
            ->assertJsonValidationErrors(['name', 'email', 'password', 'password_confirmation']);
        $this->assertOpenApi($this->postJson('/api/v1'.$path, $this->registration()), 'POST', $path, 201)
            ->assertJsonPath('user.email', 'new@example.test')
            ->assertJsonPath('memberships', []);
        $user = User::query()->where('email', 'new@example.test')->firstOrFail();
        $this->assertAuthenticatedAs($user, 'web');

        Notification::assertSentTo($user, VerifyEmail::class, function (VerifyEmail $mail) use ($user): bool {
            $url = $mail->toMail($user)->actionUrl;
            $this->assertStringContainsString('/email/verify/'.$user->id.'/', $url);
            $this->get($url)->assertRedirect('/preview/?verified=1');

            return $user->refresh()->hasVerifiedEmail();
        });
    }

    public function test_first_run_provisions_the_owner_and_then_closes(): void
    {
        $path = '/setup';
        $this->assertOpenApi($this->postJson('/api/v1'.$path), 'POST', $path, 422)
            ->assertJsonValidationErrors(['workspace_name']);
        $this->assertOpenApi(
            $this->postJson('/api/v1'.$path, $this->registration() + ['workspace_name' => 'First Company']), 'POST', $path, 201,
        )->assertJsonPath('me.memberships.0.role', 'owner')->assertJsonPath('workspace.slug', 'first-company');
        $this->assertOpenApi($this->getJson('/api/v1'.$path), 'GET', $path, 200)->assertExactJson(['required' => false]);
        $this->assertOpenApi($this->postJson('/api/v1'.$path), 'POST', $path, 403)
            ->assertJsonPath('code', 'setup_complete');
    }

    public function test_password_recovery_is_non_enumerating_and_consumes_the_token_once(): void
    {
        $user = User::factory()->create();
        $forgot = '/auth/password/forgot';
        foreach ([$user->email, 'missing@example.test', $user->email] as $email) {
            $this->assertOpenApi($this->postJson('/api/v1'.$forgot, ['email' => $email]), 'POST', $forgot, 202);
        }

        $notification = Notification::sent($user, ResetPassword::class)->sole();
        $this->assertStringContainsString('/preview/reset-password/'.$notification->token.'?email=', $notification->toMail($user)->actionUrl);
        config(['app.spa_base_path' => '/']);
        $this->assertStringContainsString('/reset-password/test-token?email=', SpaLinks::passwordReset($user, 'test-token'));
        $this->assertSame('/invite/test-token', parse_url(SpaLinks::invitation('test-token'), PHP_URL_PATH));

        $reset = '/auth/password/reset';
        $body = [
            'email' => $user->email, 'token' => $notification->token,
            'password' => 'new-password', 'password_confirmation' => 'new-password',
        ];
        $this->assertOpenApi($this->postJson('/api/v1'.$reset, $body), 'POST', $reset, 204);
        $this->assertTrue(Hash::check('new-password', $user->refresh()->password));
        $this->assertFalse(Password::tokenExists($user, $notification->token));
        $this->assertOpenApi($this->postJson('/api/v1'.$reset, $body), 'POST', $reset, 422)
            ->assertJsonValidationErrors(['token']);
    }

    public function test_profile_edit_verification_confirmation_and_account_deletion(): void
    {
        $user = User::factory()->create();
        $this->actingAs($user);
        $this->assertOpenApi($this->patchJson('/api/v1/me', ['name' => 'New Name']), 'PATCH', '/me', 200)
            ->assertJsonPath('name', 'New Name');
        Notification::assertNothingSent();

        $this->assertOpenApi($this->patchJson('/api/v1/me', ['email' => 'updated@example.test']), 'PATCH', '/me', 200)
            ->assertJsonPath('email_verified_at', null);
        Notification::assertSentToTimes($user, VerifyEmail::class, 1);

        $verify = '/auth/email/verification-notification';
        $this->assertOpenApi($this->postJson('/api/v1'.$verify), 'POST', $verify, 202);
        Notification::assertSentToTimes($user, VerifyEmail::class, 2);

        $confirm = '/auth/password/confirm';
        $this->assertOpenApi($this->postJson('/api/v1'.$confirm, ['password' => 'wrong']), 'POST', $confirm, 422)
            ->assertJsonValidationErrors(['password']);
        $this->assertOpenApi($this->postJson('/api/v1'.$confirm, ['password' => 'password']), 'POST', $confirm, 204)
            ->assertSessionHas('auth.password_confirmed_at');

        $body = ['current_password' => 'password', 'password' => 'new-password', 'password_confirmation' => 'new-password'];
        $this->assertOpenApi($this->putJson('/api/v1/me/password', $body), 'PUT', '/me/password', 204);
        $this->assertOpenApi($this->deleteJson('/api/v1/me', ['password' => 'password']), 'DELETE', '/me', 422)
            ->assertJsonValidationErrors(['password']);
        $this->assertOpenApi($this->deleteJson('/api/v1/me', ['password' => 'new-password']), 'DELETE', '/me', 204);
        $this->assertModelMissing($user);
        $this->assertGuest('web');
    }

    private function registration(): array
    {
        return [
            'name' => 'New Account', 'email' => 'new@example.test',
            'password' => 'strong-password', 'password_confirmation' => 'strong-password',
        ];
    }

    private function forgetAuth(): void
    {
        Auth::forgetGuards();
        Auth::shouldUse('web');
    }
}
