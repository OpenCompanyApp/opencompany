<?php

namespace App\Http\Requests\V1\Account;

use App\Domain\Accounts\Application\WorkspaceSearch;
use App\Http\Requests\V1\CursorRequest;
use Illuminate\Support\Str;
use Illuminate\Validation\Rule;

/** Validates search query fields and the selected resource type's cursor key. */
class SearchRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + [
            'q' => ['required', 'string', 'max:255', 'not_regex:/\x00/'],
            'type' => ['required', Rule::in(WorkspaceSearch::TYPES)],
            'user_type' => ['sometimes', 'required', 'prohibited_unless:type,users', Rule::in(['human', 'agent'])],
        ];
    }

    public function resultCursor(): ?string
    {
        return $this->cursor([
            'id' => fn (mixed $id): bool => is_string($id) && $id !== '' && strlen($id) <= 255 && ! str_contains($id, "\0")
                && ($this->validated('type') !== 'tasks' || Str::isUuid($id)),
        ]);
    }
}
