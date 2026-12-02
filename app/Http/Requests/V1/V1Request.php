<?php

namespace App\Http\Requests\V1;

use App\Models\User;
use Illuminate\Foundation\Http\FormRequest;

/**
 * Uses Laravel validation exceptions so the v1 renderer always returns the
 * error envelope. Authentication and tenant boundaries are route middleware.
 */
abstract class V1Request extends FormRequest
{
    /** @return array<string, mixed> */
    abstract public function rules(): array;

    /**
     * Body fields must come from the body. A client cannot accidentally submit
     * account credentials in a URL query string that may be logged by proxies.
     *
     * @return array<string, mixed>
     */
    public function validationData(): array
    {
        return ($this->isJson() ? $this->json()->all() : $this->request->all()) + $this->allFiles();
    }

    /** Return the already-authenticated actor on routes protected by auth:sanctum. */
    public function actor(): User
    {
        /** @var User $actor */
        $actor = $this->user();

        return $actor;
    }
}
