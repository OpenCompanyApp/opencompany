<?php

namespace App\Http\Requests\V1\Chat;

use App\Http\Requests\V1\V1Request;

/** Public and private channel inputs. DM creation is a separate operation. */
class CreateChannelRequest extends V1Request
{
    public function rules(): array
    {
        return [
            'name' => ['required', 'string', 'max:255'],
            'description' => ['nullable', 'string', 'max:10000'],
            'type' => ['sometimes', 'required', 'in:public,private'],
            'member_ids' => ['sometimes', 'array', 'list', 'max:100'],
            'member_ids.*' => ['required', 'string', 'max:255', 'distinct:strict'],
        ];
    }
}
