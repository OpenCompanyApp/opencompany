<?php

namespace Database\Seeders\E2E;

use App\Models\Document;
use App\Models\DocumentVersion;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Str;

/** Deterministic API-visible documents for the backend-neutral Docs browser workflows. */
class DocsSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::where('slug', 'test-workspace')->firstOrFail();
        $owner = User::where('email', 'owner@example.test')->firstOrFail();

        // The fixtures have no dependency on a configured embedding provider.
        Document::withoutEvents(function () use ($workspace, $owner): void {
            $folder = Document::firstOrCreate(
                ['workspace_id' => $workspace->id, 'title' => 'Docs Fixture Folder'],
                ['id' => Str::uuid()->toString(), 'content' => '', 'is_folder' => true, 'author_id' => $owner->id],
            );
            $document = Document::firstOrCreate(
                ['workspace_id' => $workspace->id, 'title' => 'Docs Fixture'],
                ['id' => Str::uuid()->toString(), 'content' => 'Current draft about the lighthouse.', 'author_id' => $owner->id],
            );
            Document::firstOrCreate(
                ['workspace_id' => $workspace->id, 'title' => 'Nested Fixture'],
                ['id' => Str::uuid()->toString(), 'parent_id' => $folder->id, 'content' => 'Nested content', 'author_id' => $owner->id],
            );
            $document->versions()->firstOrCreate(
                ['version_number' => 1],
                [
                    'id' => Str::uuid()->toString(), 'title' => $document->title,
                    'content' => 'The original lighthouse draft.', 'author_id' => $owner->id,
                    'change_description' => 'Initial draft',
                ],
            );
        });
    }
}
