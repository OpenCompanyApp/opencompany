<?php

namespace App\Http\Api\V1;

use Symfony\Component\HttpKernel\Exception\HttpException;

/** An expected v1 failure with an operation-specific public code. */
class ApiProblem extends HttpException
{
    public function __construct(int $status, public readonly string $problemCode, string $message)
    {
        parent::__construct($status, $message);
    }
}
