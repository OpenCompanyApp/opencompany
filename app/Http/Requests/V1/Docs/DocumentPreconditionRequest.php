<?php

namespace App\Http\Requests\V1\Docs;

use App\Http\Requests\V1\V1Request;
use Illuminate\Validation\ValidationException;

/** Parses one strong document ETag. The domain checks it under the write lock. */
class DocumentPreconditionRequest extends V1Request
{
    public function rules(): array
    {
        return [];
    }

    public function baseVersion(): ?string
    {
        $header = $this->header('If-Match');
        if ($header === null) {
            return null;
        }
        if (preg_match('/^"([a-f0-9]{64})"$/D', $header, $match) !== 1) {
            throw ValidationException::withMessages(['if_match' => 'Supply the strong ETag returned for this document.']);
        }

        return $match[1];
    }
}
