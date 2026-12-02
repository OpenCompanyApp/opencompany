<?php

namespace App\Http\Requests\V1\TablesLists;

use App\Http\Requests\V1\V1Request;

/** The download GET takes its format from the query. URL issuance takes a JSON body. */
final class ExportRequest extends V1Request
{
    public function validationData(): array
    {
        return $this->isMethod('GET') ? $this->query() : parent::validationData();
    }

    public function rules(): array
    {
        return ['format' => ['required', 'in:csv,json']];
    }
}
