<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\CursorRequest;

/** Defaults to active templates, with an explicit option for management clients. */
final class TemplateListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + ['state' => ['sometimes', 'required', 'in:active,all']];
    }
}
