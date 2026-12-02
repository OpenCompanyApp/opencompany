<?php

namespace App\Http\Api\V1;

use App\Http\Requests\V1\V1Request;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\Crypt;
use Illuminate\Support\Facades\DB;
use Illuminate\Validation\ValidationException;

/**
 * HTTP idempotency for v1 creation. The resource and its replay receipt
 * share a transaction; a lost response can be replayed for 24 hours.
 */
class IdempotentReplay
{
    /**
     * Call after the operation's authorization and workspace target checks,
     * including on requests that may return an existing receipt.
     *
     * @param  callable(): JsonResponse  $create
     */
    public function run(V1Request $request, callable $create, bool $sensitive = false, int $ttlMinutes = 1440): JsonResponse
    {
        $key = $request->header('Idempotency-Key');
        if (! is_string($key) || ! preg_match('/^[A-Za-z0-9._~-]{1,128}$/D', $key)) {
            throw ValidationException::withMessages(['idempotency_key' => 'A valid Idempotency-Key header is required.']);
        }

        $scope = hash('sha256', json_encode([
            (string) $request->actor()->id, workspace()->id, $request->method(), $request->path(), $key,
        ], JSON_THROW_ON_ERROR));
        $hash = hash('sha256', json_encode($this->canonicalize($request->validated()), JSON_THROW_ON_ERROR));

        return DB::transaction(function () use ($scope, $hash, $create, $sensitive, $ttlMinutes): JsonResponse {
            if (DB::getDriverName() === 'pgsql'
                && ! DB::selectOne('SELECT pg_try_advisory_xact_lock(hashtextextended(?, 0)) AS acquired', [$scope])->acquired) {
                throw new ApiProblem(409, 'conflict', 'A request with this idempotency key is in progress.');
            }

            // Keep the existing table and hash format so deployed Work receipts survive the move.
            $records = DB::table('work_request_replays');
            $existing = (clone $records)->where('scope_hash', $scope)->where('expires_at', '>', now())->first();
            if ($existing) {
                if ($existing->payload_hash !== $hash) {
                    throw new ApiProblem(409, 'conflict', 'This idempotency key was already used with a different payload.');
                }

                // A credential-issuing operation may replay only to its original
                // actor. Never store its response body in plaintext.
                $body = $sensitive ? Crypt::decryptString($existing->body) : $existing->body;
                $headers = $sensitive ? ['Cache-Control' => 'no-store'] : [];

                return new JsonResponse($body, 201, $headers, json: true);
            }

            $records->where('expires_at', '<=', now())->delete();
            $response = $create();
            DB::table('work_request_replays')->insert([
                'scope_hash' => $scope,
                'payload_hash' => $hash,
                'body' => $sensitive ? Crypt::encryptString((string) $response->getContent()) : $response->getContent(),
                'expires_at' => now()->addMinutes($ttlMinutes),
            ]);

            return $response;
        });
    }

    /**
     * Sort object fields recursively while preserving the order of lists.
     *
     * @param  array<array-key, mixed>  $value
     * @return array<array-key, mixed>
     */
    private function canonicalize(array $value): array
    {
        if (! array_is_list($value)) {
            ksort($value);
        }

        return array_map(fn ($item) => is_array($item) ? $this->canonicalize($item) : $item, $value);
    }
}
