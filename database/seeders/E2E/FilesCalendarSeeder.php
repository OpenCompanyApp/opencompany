<?php

namespace Database\Seeders\E2E;

use App\Models\CalendarEvent;
use App\Models\User;
use App\Models\Workspace;
use App\Services\FileSystemService;
use Illuminate\Database\Seeder;

/** Seeds a folder and a current event for each independent color-mode workflow. */
class FilesCalendarSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::where('slug', 'test-workspace')->firstOrFail();
        $owner = User::where('email', 'owner@example.test')->firstOrFail();
        $files = app(FileSystemService::class);

        foreach (['Light', 'Dark'] as $mode) {
            $files->createFolder($workspace->id, null, "Project files ($mode)", $owner->id);
            CalendarEvent::updateOrCreate([
                'workspace_id' => $workspace->id,
                'title' => "Planning session ($mode)",
            ], [
                'start_at' => now()->addDay()->setTime(12, 0),
                'end_at' => now()->addDay()->setTime(13, 0),
                'created_by' => $owner->id,
                'color' => 'blue',
            ]);
        }
    }
}
