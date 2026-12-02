<?php

namespace App\Http\Api\V1;

use App\Domain\Accounts\Application\InvalidCredentials;
use App\Domain\Authorization\Application\AuthorizationDenied;
use Illuminate\Auth\AuthenticationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\HttpKernel\Exception\HttpExceptionInterface;
use Throwable;

/** Translates framework and domain exceptions into the public v1 error envelope. */
class ApiErrors
{
    public static function applies(Request $request): bool
    {
        return $request->is('api/v1', 'api/v1/*');
    }

    public static function render(Throwable $exception, Request $request): ?JsonResponse
    {
        if (! self::applies($request)) {
            return null;
        }

        if ($exception instanceof ValidationException) {
            return response()->json([
                'message' => $exception->getMessage(),
                'code' => $exception instanceof InvalidCredentials ? 'invalid_credentials' : 'validation_failed',
                'errors' => $exception->errors(),
            ], $exception->status);
        }

        $status = match (true) {
            $exception instanceof AuthenticationException => 401,
            $exception instanceof HttpExceptionInterface => $exception->getStatusCode(),
            default => 500,
        };
        $code = match ($status) {
            400 => 'bad_request',
            401 => 'unauthenticated',
            403 => 'forbidden',
            404 => 'not_found',
            405 => 'method_not_allowed',
            409 => 'conflict',
            412 => 'precondition_failed',
            413 => 'payload_too_large',
            415 => 'unsupported_media_type',
            419 => 'csrf_mismatch',
            422 => 'validation_failed',
            428 => 'precondition_required',
            429 => 'rate_limited',
            503 => 'service_unavailable',
            default => $status >= 500 ? 'server_error' : 'http_error',
        };

        // Keep missing and concealed records indistinguishable and never expose
        // internal exception messages or debug stack traces on the wire.
        $message = match ($status) {
            401 => 'Unauthenticated.',
            404 => 'Not found.',
            default => $status >= 500 || $exception->getMessage() === ''
                ? (Response::$statusTexts[$status] ?? 'Request failed.')
                : $exception->getMessage(),
        };

        if ($exception instanceof ApiProblem) {
            $code = $exception->problemCode;
        } elseif ($exception instanceof AuthorizationDenied && $status !== 404) {
            $code = $exception->decision->reasonCode;
        }

        return response()->json(
            ['message' => $message, 'code' => $code],
            $status,
            $exception instanceof HttpExceptionInterface ? $exception->getHeaders() : [],
        );
    }
}
