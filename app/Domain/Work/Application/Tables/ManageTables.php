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
use Illuminate\Validation\ValidationException;

/**
 * Shared table mutations for the legacy and versioned APIs. Transport callers
 * authorize the workspace and resolve the table before operating on its children.
 */
final class ManageTables
{
    /**
     * Create a table and its initial schema atomically.
     *
     * @param  array<string, mixed>  $fields
     */
    public function create(Workspace $workspace, array $fields, ?string $creatorId): DataTable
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

    /**
     * Serialize appends against other column appends and reorders on this table.
     *
     * @param  array<string, mixed>  $fields
     */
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

    /**
     * Append a batch in one transaction so a failed insert leaves no partial writes.
     *
     * @param  iterable<array<array-key, mixed>>  $cells
     * @return Collection<int, DataTableRow>
     */
    public function addRows(DataTable $table, iterable $cells, ?string $creatorId, bool $strict = false): Collection
    {
        return DB::transaction(fn (): Collection => (new DataTableRow)->newCollection(
            iterator_to_array($this->insertRows($table, $cells, $creatorId, $strict), preserve_keys: false),
        ));
    }

    /**
     * Resolve submitted column IDs before an HTTP receipt can return rows.
     *
     * @param  list<array<array-key, mixed>>  $rows
     */
    public function assertRowReferences(DataTable $table, array $rows): void
    {
        $columns = array_fill_keys($table->columns()->pluck('id')->all(), true);
        foreach ($rows as $data) {
            $this->checkCellKeys($data, $columns);
        }
    }

    /**
     * Consume the import atomically without keeping every persisted model in memory.
     *
     * @param  iterable<array<array-key, mixed>>  $cells
     */
    public function importRows(DataTable $table, iterable $cells, string $creatorId): int
    {
        return DB::transaction(fn (): int => iterator_count($this->insertRows($table, $cells, $creatorId, strict: true)));
    }

    /**
     * Yield persisted rows to a caller that owns the transaction boundary.
     *
     * @param  iterable<array<array-key, mixed>>  $cells
     * @return \Generator<int, DataTableRow>
     */
    private function insertRows(DataTable $table, iterable $cells, ?string $creatorId, bool $strict): \Generator
    {
        $columns = $strict ? array_fill_keys($table->columns()->pluck('id')->all(), true) : null;
        foreach ($cells as $data) {
            if ($columns !== null) {
                $this->checkCellKeys($data, $columns);
            }
            yield $table->rows()->create(['data' => $data, 'created_by' => $creatorId]);
        }
    }

    /**
     * Merge cell changes against the latest committed data under the row lock.
     *
     * @param  array<array-key, mixed>  $cells
     */
    public function updateRow(DataTableRow $row, array $cells, bool $merge, bool $strict = false): DataTableRow
    {
        return DB::transaction(function () use ($row, $cells, $merge, $strict): DataTableRow {
            $current = $row->newQuery()->lockForUpdate()->findOrFail($row->id);
            if ($strict) {
                $this->checkCellKeys($cells, array_fill_keys($current->table->columns()->pluck('id')->all(), true));
            }
            $current->update(['data' => $merge ? array_replace($current->data ?? [], $cells) : $cells]);

            return $current;
        });
    }

    /**
     * Unknown column IDs are concealed the same way as other foreign child IDs.
     *
     * @param  array<array-key, mixed>  $cells
     * @param  array<string, true>  $columns
     */
    private function checkCellKeys(array $cells, array $columns): void
    {
        if ($cells !== [] && array_is_list($cells)) {
            throw ValidationException::withMessages(['data' => 'The row must contain a map keyed by column ID.']);
        }
        abort_if(array_diff_key($cells, $columns) !== [], 404);
    }

    /**
     * Resolve all targets before changing any positions.
     *
     * @param  list<array{id: string, position: int}>  $positions
     */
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

    /**
     * Move all selected live rows to trash or roll back if any target is missing.
     *
     * @param  list<string>  $ids
     */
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
    /**
     * @param  array<string, mixed>  $fields
     * @return array<string, mixed>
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
            $config = [];
            foreach ($fields['config'] as $key => $value) {
                $config[Str::camel($key)] = $value;
            }
            $fields['config'] = $config;
        }

        return $fields;
    }

    /**
     * Persist a view after its columns have been resolved in the same table.
     *
     * @param  array<string, mixed>  $fields  Storage fields from viewFields().
     */
    public function createView(DataTable $table, array $fields): DataTableView
    {
        return $table->views()->create($fields);
    }

    /** Clone the live table. Every copied cell and view points at its new schema. */
    public function duplicate(DataTable $source, string $creatorId): DataTable
    {
        return DB::transaction(function () use ($source, $creatorId): DataTable {
            $copy = DataTable::create($source->only(['workspace_id', 'description', 'icon']) + [
                'name' => Str::limit($source->name, 250, '').' Copy',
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

    /**
     * Update a view belonging to the caller's already scoped table.
     *
     * @param array<string, mixed> $input
     */
    public function updateView(DataTable $table, string $id, array $input): DataTableView
    {
        $view = $table->views()->findOrFail($id);
        $view->update($this->viewFields($table, $input));

        return $view;
    }

    /** Delete only from the supplied scoped table. */
    public function deleteView(DataTable $table, string $id): void
    {
        $table->views()->findOrFail($id)->delete();
    }

    /**
     * Remap column references stored in the view's configuration and rules.
     *
     * @param  array<string, string>  $columnIds
     * @return array<string, mixed>
     */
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
