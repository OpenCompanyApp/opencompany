<?php

namespace App\Http\Resources\V1\TablesLists;

use App\Http\Resources\V1\V1Resource;
use App\Models\ListTemplate;
use Illuminate\Http\Request;

/** Versioned template representation for the workspace lists contract. */
final class TemplateResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var ListTemplate $record */
        $record = $this->resource;

        return [
            'id' => (string) $record->id,
            'name' => $record->name,
            'description' => $record->description,
            'default_title' => $record->default_title,
            'default_description' => $record->default_description,
            'default_priority' => $record->default_priority,
            'default_assignee_id' => $record->default_assignee_id,
            'estimated_cost' => $record->estimated_cost === null ? null : (float) $record->estimated_cost,
            'tags' => $record->tags,
            'created_by' => $record->created_by_id,
            'is_active' => $record->is_active,
            'usage_count' => (int) $record->usage_count,
        ];
    }
}
