<?php

namespace App\Domain\Work\Application\Tables;

use App\Models\DataTable;
use App\Models\DataTableColumn;
use App\Models\DataTableRow;
use App\Models\DataTableView;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Support\Arr;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;

/**
 * Shared table mutations for the legacy and versioned APIs. Transport callers
 * authorize the workspace and resolve the table before operating on its children.
 */
final class ManageTables
{
    /** Create a table and its initial schema atomically. */
    public function create(Workspace $workspace, array $fields, string $creatorId): DataTable
    {
        return DB::transaction(function () use ($workspace, $fields, $creatorId): DataTable {
            $table = DataTable::create(Arr::only($fields, ['name', 'description', 'icon']) + [
                'workspace_id' => $workspace->id,
                'created_by' => $creatorId,
            ]);

            foreach ($fields['columns'] ?? [] as $order => $column) {
                $table->columns()->create($column + ['type' => 'text', 'order' => $order, 'required' => false]);
            }

            return $table;
        });
    }

    /** Serialize appends against other column appends and reorders on this table. */
    public function addColumn(DataTable $table, array $fields): DataTableColumn
    {
        return DB::transaction(function () use ($table, $fields): DataTableColumn {
            DataTable::query()->lockForUpdate()->findOrFail($table->id);

            return $table->columns()->create($fields + [
                'order' => ($table->columns()->reorder()->max('order') ?? -1) + 1,
                'required' => false,
            ]);
        });
    }

    /** Append a batch in one transaction so a failed insert leaves no partial import. */
    public function addRows(DataTable $table, iterable $cells, string $creatorId): Collection
    {
        return DB::transaction(function () use ($table, $cells, $creatorId): Collection {
            $rows = (new DataTableRow)->newCollection();
            foreach ($cells as $data) {
                $rows->push($table->rows()->create(['data' => $data, 'created_by' => $creatorId]));
            }

            return $rows;
        });
    }

    /** Merge cell changes against the latest committed data under the row lock. */
    public function updateRow(DataTableRow $row, array $cells, bool $merge): DataTableRow
    {
        return DB::transaction(function () use ($row, $cells, $merge): DataTableRow {
            $current = $row->newQuery()->lockForUpdate()->findOrFail($row->id);
            $current->update(['data' => $merge ? array_replace($current->data ?? [], $cells) : $cells]);

            return $current;
        });
    }

    /** Resolve all targets before changing any positions. */
    public function reorderColumns(DataTable $table, array $positions, bool $strict = true): void
    {
        DB::transaction(function () use ($table, $positions, $strict): void {
            DataTable::query()->lockForUpdate()->findOrFail($table->id);
            foreach ($positions as $position) {
                $column = $table->columns()->find($position['id']);
                abort_if($strict && $column === null, 404);
                $column?->update(['order' => $position['position']]);
            }
        });
    }

    /** Move all selected live rows to trash or roll back if any target is missing. */
    public function trashRows(DataTable $table, array $ids, bool $strict = true): void
    {
        DB::transaction(function () use ($table, $ids, $strict): void {
            $rows = $table->rows()->whereKey($ids)->orderBy('id')->lockForUpdate()->get();
            abort_if($strict && $rows->count() !== count($ids), 404);
            foreach ($rows as $row) {
                $row->delete();
            }
        });
    }

    /**
     * Validate known column references in a v1 view. Keep the existing inner
     * keys in storage while legacy table editors and tools still read them.
     */
    public function viewFields(DataTable $table, array $fields): array
    {
        $ids = array_filter([
            ...($fields['hidden_columns'] ?? []),
            ...array_column($fields['sorts'] ?? [], 'column_id'),
            ...array_values($fields['config'] ?? []),
        ]);
        if ($ids !== []) {
            abort_unless($table->columns()->whereKey(array_unique($ids))->count() === count(array_unique($ids)), 404);
        }

        foreach ($fields['sorts'] ?? [] as $index => $sort) {
            $fields['sorts'][$index] = ['columnId' => $sort['column_id'], 'direction' => $sort['direction']];
        }
        if (isset($fields['config'])) {
            $fields['config'] = collect($fields['config'])->mapWithKeys(
                static fn ($value, $key) => [Str::camel($key) => $value]
            )->all();
        }

        return $fields;
    }

    /** Clone the live table. Every copied cell and view points at its new schema. */
    public function duplicate(DataTable $source, string $creatorId): DataTable
    {
        return DB::transaction(function () use ($source, $creatorId): DataTable {
            $copy = DataTable::create($source->only(['workspace_id', 'description', 'icon']) + [
                'name' => $source->name.' Copy',
                'created_by' => $creatorId,
            ]);

            $columnIds = [];
            foreach ($source->columns()->get() as $column) {
                $newColumn = $copy->columns()->create($column->only(['name', 'type', 'options', 'order', 'required']));
                $columnIds[$column->id] = $newColumn->id;
            }

            foreach ($source->views()->get() as $view) {
                $copy->views()->create($this->copyViewFields($view, $columnIds));
            }

            foreach ($source->rows()->lazyById() as $row) {
                $data = [];
                foreach ($row->data ?? [] as $columnId => $value) {
                    if (isset($columnIds[$columnId])) {
                        $data[$columnIds[$columnId]] = $value;
                    }
                }
                $copy->rows()->create(['data' => $data, 'created_by' => $creatorId]);
            }

            return $copy;
        });
    }

    /** Remap column references stored in the view's configuration and rules. */
    private function copyViewFields(DataTableView $view, array $columnIds): array
    {
        $fields = $view->only(['name', 'type', 'filters', 'sorts', 'hidden_columns', 'config']);
        foreach (['filters', 'sorts', 'hidden_columns', 'config'] as $field) {
            if (is_array($fields[$field])) {
                array_walk_recursive($fields[$field], static function (mixed &$value) use ($columnIds): void {
                    if (is_string($value) && isset($columnIds[$value])) {
                        $value = $columnIds[$value];
                    }
                });
            }
        }

        return $fields;
    }
}
