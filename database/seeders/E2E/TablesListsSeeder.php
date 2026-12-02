<?php

namespace Database\Seeders\E2E;

use App\Models\DataTable;
use App\Models\ListItem;
use App\Models\ListStatus;
use App\Models\Workspace;
use Illuminate\Database\Seeder;
use Illuminate\Support\Str;

/** Reference data for the backend-neutral tables and lists browser flows. */
final class TablesListsSeeder extends Seeder
{
    public function run(): void
    {
        $workspace = Workspace::query()->where('slug', 'test-workspace')->firstOrFail();

        $table = DataTable::query()->firstOrCreate(
            ['workspace_id' => $workspace->id, 'name' => 'Reference Inventory'],
            ['description' => 'Shared office equipment', 'icon' => 'ph:package', 'created_by' => $workspace->owner_id],
        );
        $column = $table->columns()->firstOrCreate(['name' => 'Equipment'], ['type' => 'text']);
        $table->rows()->firstOrCreate(['created_by' => $workspace->owner_id], ['data' => [$column->id => 'Desk lamp']]);

        foreach ([
            ['name' => 'Backlog', 'slug' => 'backlog', 'color' => 'neutral', 'icon' => 'ph:circle-dashed', 'is_default' => true, 'is_done' => false],
            ['name' => 'In Progress', 'slug' => 'in_progress', 'color' => 'blue', 'icon' => 'ph:circle-half', 'is_default' => false, 'is_done' => false],
            ['name' => 'Done', 'slug' => 'done', 'color' => 'green', 'icon' => 'ph:check-circle', 'is_default' => false, 'is_done' => true],
        ] as $position => $status) {
            ListStatus::query()->firstOrCreate(
                ['workspace_id' => $workspace->id, 'slug' => $status['slug']],
                $status + ['id' => Str::uuid()->toString(), 'position' => $position],
            );
        }

        $project = ListItem::query()->firstOrCreate(
            ['workspace_id' => $workspace->id, 'title' => 'Office Move', 'is_folder' => true],
            ['id' => Str::uuid()->toString(), 'description' => '', 'status' => 'backlog'],
        );
        ListItem::query()->firstOrCreate(
            ['workspace_id' => $workspace->id, 'parent_id' => $project->id, 'title' => 'Book movers'],
            ['id' => Str::uuid()->toString(), 'description' => '', 'status' => 'backlog'],
        );
    }
}
