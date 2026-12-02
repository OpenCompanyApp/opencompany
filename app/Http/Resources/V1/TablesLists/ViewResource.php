<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\DataTableView;
use Illuminate\Http\Request;
use Illuminate\Support\Str;

/** Normalize persisted legacy keys only at the versioned representation boundary. */
final class ViewResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var DataTableView $view */
        $view = $this->resource;

        return [
            'id' => (string) $view->id,
            'table_id' => (string) $view->table_id,
            'name' => $view->name,
            'type' => $view->type,
            'hidden_columns' => $view->hidden_columns,
            'filters' => $view->filters === null ? null : array_map(
                fn (array $filter): object => (object) $this->snakeKeys($filter), $view->filters,
            ),
            'sorts' => $view->sorts === null ? null : array_map($this->snakeKeys(...), $view->sorts),
            'config' => $view->config === null ? null : (object) $this->snakeKeys($view->config),
        ];
    }

    /**
     * @param  array<string, mixed>  $fields
     * @return array<string, mixed>
     */
    private function snakeKeys(array $fields): array
    {
        return collect($fields)->mapWithKeys(static fn ($value, $key) => [Str::snake($key) => $value])->all();
    }
}
