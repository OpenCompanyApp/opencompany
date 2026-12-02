<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** Project and item fields. Changes to hierarchy are validated with the workspace lock held. */
final class ItemRequest extends V1Request
{
    public const PRIORITY = 'in:low,medium,high,urgent';

    public function rules(): array
    {
        $template = $this->routeIs('api.v1.list-templates.items.store');
        $create = $this->isMethod('POST');

        return [
            'title' => [$create && ! $template ? 'required' : 'sometimes', 'required', 'string', 'max:255'],
            'description' => ['sometimes', 'string', 'max:65000'],
            'parent_id' => [$template ? 'required' : 'nullable', 'string', 'max:255'],
            'status' => ['sometimes', 'required', 'string', 'max:50'],
            'priority' => ['sometimes', self::PRIORITY],
            'assignee_id' => ['nullable', 'string', 'max:255'],
            'channel_id' => ['nullable', 'string', 'max:255'],
            'due_date' => ['nullable', 'date_format:Y-m-d'],
            'collaborator_ids' => ['sometimes', 'array', 'list', 'max:100'],
            'collaborator_ids.*' => ['required', 'string', 'max:255', 'distinct'],
            ...($create && ! $template ? ['is_folder' => ['sometimes', 'boolean']] : []),
            ...(! $create ? ['position' => ['sometimes', 'integer', 'min:0', 'max:2147483647']] : []),
        ];
    }
}
