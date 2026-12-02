<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Http\Api\V1\ApiProblem;
use App\Http\Requests\V1\V1Request;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;
use Illuminate\Validation\ValidationException;

/**
 * HTTP idempotency for work creation. The record and its committed response
 * share a transaction; a lost response can be replayed for 24 hours.
 */
class ReplayWorkCreation
{
    /** @param callable(): JsonResponse $create */
    public function run(V1Request $request, callable $create): JsonResponse
    {
        $key = $request->header('Idempotency-Key');
        if (! is_string($key) || ! preg_match('/^[A-Za-z0-9._~-]{1,128}$/D', $key)) {
            throw ValidationException::withMessages(['idempotency_key' => 'A valid Idempotency-Key header is required.']);
        }

        $scope = hash('sha256', json_encode([
            (string) $request->actor()->id, workspace()->id, $request->method(), $request->path(), $key,
        ], JSON_THROW_ON_ERROR));
        // These create operations accept only scalar fields. Sorting makes
        // repeated JSON requests independent of property ordering.
        $payload = $request->validated();
        ksort($payload);
        $hash = hash('sha256', json_encode($payload, JSON_THROW_ON_ERROR));

        return DB::transaction(function () use ($scope, $hash, $create): JsonResponse {
            if (DB::getDriverName() === 'pgsql'
                && ! DB::selectOne('SELECT pg_try_advisory_xact_lock(hashtextextended(?, 0)) AS acquired', [$scope])->acquired) {
                throw new ApiProblem(409, 'conflict', 'A request with this idempotency key is in progress.');
            }

            $records = DB::table('work_request_replays');
            $existing = (clone $records)->where('scope_hash', $scope)->where('expires_at', '>', now())->first();
            if ($existing) {
                if ($existing->payload_hash !== $hash) {
                    throw new ApiProblem(409, 'conflict', 'This idempotency key was already used with a different payload.');
                }

                return new JsonResponse($existing->body, 201, [], json: true);
            }

            $records->where('expires_at', '<=', now())->delete();
            $response = $create();
            DB::table('work_request_replays')->insert([
                'scope_hash' => $scope,
                'payload_hash' => $hash,
                'body' => $response->getContent(),
                'expires_at' => now()->addDay(),
            ]);

            return $response;
        });
    }
}
