<?php

namespace App\Agents\Tools\Tables;

use App\Domain\Trash\Application\DefinitionTrash;
use App\Models\DataTable;
use App\Models\User;
use Illuminate\Contracts\JsonSchema\JsonSchema;
use Laravel\Ai\Contracts\Tool;
use Laravel\Ai\Tools\Request;

/** Moves a workspace table and its data to trash through the gated tool pipeline. */
class DeleteTable implements Tool
{
    public function __construct(
        private User $agent,
    ) {}

    public function description(): string
    {
        return 'Move a data table to trash, preserving its columns, rows, and views for restore.';
    }

    public function schema(JsonSchema $schema): array
    {
        return [
            'tableId' => $schema
                ->string()
                ->description('The UUID of the table to delete.')
                ->required(),
        ];
    }

    public function handle(Request $request): string
    {
        try {
            $table = DataTable::forWorkspace()->findOrFail($request['tableId']);
            $name = $table->name;
            app(DefinitionTrash::class)->mutate($this->agent, workspace(), DataTable::class, $table->id, 'delete');

            return "Table {$name} moved to trash.";
        } catch (\Throwable $e) {
            return "Error managing table: {$e->getMessage()}";
        }
    }
}
