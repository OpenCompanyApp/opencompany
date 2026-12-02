<?php

namespace Database\Seeders\E2E;

use App\Models\DataTable;
use App\Models\User;
use App\Models\Workspace;
use App\Models\WorkspaceMember;
use Illuminate\Database\Seeder;
use Illuminate\Support\Facades\Hash;

/** Dedicated Team fixture with separate requester and approver identities. */
class PurgeSeeder extends Seeder
{
    public function run(): void
    {
        $requester = User::query()->where('email', 'purge-requester@example.test')->first()
            ?? User::factory()->create([
                'name' => 'Purge Requester',
                'email' => 'purge-requester@example.test',
                'password' => Hash::make('Fixture-password-2026'),
            ]);
        $approver = User::query()->where('email', 'purge-approver@example.test')->first()
            ?? User::factory()->create([
                'name' => 'Purge Approver',
                'email' => 'purge-approver@example.test',
                'password' => Hash::make('Fixture-password-2026'),
            ]);
        $workspace = Workspace::firstOrCreate(['slug' => 'purge-team'], [
            'name' => 'Purge Team',
            'owner_id' => $requester->id,
            'governance_preset' => 'team',
        ]);
        WorkspaceMember::firstOrCreate(['workspace_id' => $workspace->id, 'user_id' => $requester->id], ['role' => 'owner']);
        WorkspaceMember::firstOrCreate(['workspace_id' => $workspace->id, 'user_id' => $approver->id], ['role' => 'approver']);

        foreach (['light', 'dark'] as $scheme) {
            $table = DataTable::withTrashed()->firstOrCreate([
                'workspace_id' => $workspace->id,
                'name' => 'Retired inventory ('.$scheme.')',
            ], ['created_by' => $requester->id]);
            if (! $table->trashed()) {
                $table->forceFill(['deleted_at' => now()->subDays(31)])->save();
            }
        }
    }
}
