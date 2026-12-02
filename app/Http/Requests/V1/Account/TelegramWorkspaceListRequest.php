<?php

namespace App\Http\Requests\V1\Account;

use App\Http\Requests\V1\CursorRequest;
use Illuminate\Support\Str;

/** Discovery uses POST to keep signed init_data out of URLs and access logs. */
class TelegramWorkspaceListRequest extends CursorRequest
{
    public function rules(): array
    {
        return parent::rules() + ['init_data' => TelegramLaunchRequest::INIT_DATA_RULES];
    }

    /** @return array<string, mixed> */
    public function validationData(): array
    {
        return $this->isJson() ? $this->json()->all() : $this->request->all();
    }

    public function workspaceCursor(): ?string
    {
        return $this->cursor(['id' => fn (mixed $id): bool => is_string($id) && Str::isUuid($id)]);
    }
}
