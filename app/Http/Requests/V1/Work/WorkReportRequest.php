<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\V1Request;

/** Query input for workspace usage reports. */
class WorkReportRequest extends V1Request
{
    public function validationData(): array
    {
        return $this->query();
    }

    public function rules(): array
    {
        return ['period' => ['sometimes', 'required', 'in:7,30,90,all']];
    }
}
