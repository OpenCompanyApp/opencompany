<?php

namespace Database\Seeders\E2E;

use App\Models\ApprovalRequest;
use App\Models\Channel;
use App\Models\IntegrationSetting;
use App\Models\User;
use App\Models\UserExternalIdentity;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Facades\Hash;
use Illuminate\Support\Str;

/** Creates independent browser fixtures for profile deletion and signed Telegram approval in both themes. */
class AccountSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::where('slug', 'test-workspace')->firstOrFail();
        $agent = User::where('workspace_id', $workspace->id)->where('name', 'Test Agent')->firstOrFail();

        IntegrationSetting::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $workspace->id,
            'integration_id' => 'telegram',
            'enabled' => true,
            // A fixture key is sufficient to verify local WebView launches. The
            // seeded approvals never dispatch a Telegram request.
            'config' => ['api_key' => 'e2e-telegram-fixture', 'bot_username' => 'e2e_fixture_bot'],
        ]);
        UserExternalIdentity::create([
            'id' => (string) Str::uuid(), 'provider' => 'telegram',
            'external_id' => '7742', 'user_id' => $workspace->owner_id,
        ]);
        $channel = Channel::factory()->create([
            'workspace_id' => $workspace->id, 'name' => 'Account Fixtures', 'creator_id' => $workspace->owner_id,
        ]);

        foreach (['light', 'dark'] as $mode) {
            $user = User::factory()->create([
                'name' => 'Account Fixture '.$mode,
                'email' => "account-{$mode}@example.test",
                'password' => Hash::make('Fixture-password-2026'),
            ]);
            $workspace->members()->attach($user, ['id' => (string) Str::uuid(), 'role' => 'member']);
            ApprovalRequest::create([
                'id' => (string) Str::uuid(),
                'workspace_id' => $workspace->id,
                'channel_id' => $channel->id,
                'requester_id' => $agent->id,
                'status' => 'pending',
                'type' => 'action',
                'description' => 'Exercise a signed Telegram approval.',
                'title' => 'Telegram rollout approval '.$mode,
            ]);
        }
    }
}
