<?php

namespace Database\Seeders\E2E;

use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Facades\Hash;
use Illuminate\Support\Str;

/**
 * Owns the initial verified owner, their first workspace and one idle agent.
 * Keep these fixture names and credentials in sync with the browser contract.
 */
class BaseSeeder extends Seeder
{
    public function run(): void
    {
        $owner = User::factory()->create([
            'id' => (string) Str::uuid(),
            'name' => 'Test Owner',
            'email' => 'owner@example.test',
            'password' => Hash::make('Fixture-password-2026'),
        ]);
        $workspace = Workspace::create([
            'name' => 'Test Workspace',
            'slug' => 'test-workspace',
            'owner_id' => $owner->id,
        ]);
        $workspace->members()->attach($owner, ['id' => (string) Str::uuid(), 'role' => 'owner']);

        User::factory()->agent('writer')->create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $workspace->id,
            'name' => 'Test Agent',
            'status' => 'idle',
        ]);
    }
}
