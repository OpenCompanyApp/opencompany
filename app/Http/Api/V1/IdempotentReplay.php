<?php

namespace App\Http\Api\V1;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Http\Requests\V1\V1Request;
use Illuminate\Database\QueryException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Facades\Crypt;
use Illuminate\Support\Facades\DB;
use Illuminate\Validation\ValidationException;
use RuntimeException;
use Symfony\Component\HttpFoundation\File\UploadedFile;
use Symfony\Component\HttpFoundation\Response as HttpResponse;

/**
 * Commits a v1 mutation and its successful response together for a 24-hour
 * replay window. Callers must resolve and authorize all references first.
 */
class IdempotentReplay
{
    /** Keep representation metadata only. Session and transport headers are generated per request. */
    private const HEADERS = ['Content-Type', 'Cache-Control', 'ETag', 'Location', 'Content-Location'];

    /**
     * Use the authenticated workspace route's actor and validated input.
     *
     * @template TResponse of JsonResponse|Response
     *
     * @param  callable(): TResponse  $operation
     * @param  array<string, mixed>|null  $payload  Override when a precondition header is also part of the intent.
     * @return TResponse
     */
    public function run(V1Request $request, callable $operation, ?array $payload = null, bool $sensitive = false, int $ttlMinutes = 1440): HttpResponse
    {
        return $this->runForActor($request, (string) $request->actor()->id, workspace()->id, $payload ?? $request->validated(), $operation, $sensitive, $ttlMinutes);
    }

    /**
     * Use a verified actor and tenant without relying on an HTTP user session.
     * Payload must contain only the validated logical inputs, never launch
     * credentials that change independently of the intent.
     *
     * @template TResponse of JsonResponse|Response
     *
     * @param  array<string, mixed>  $payload
     * @param  callable(): TResponse  $operation  Returns a Laravel JSON response or a bodyless Laravel response.
     * @return TResponse
     */
    public function runForActor(V1Request $request, string $actorId, string $workspaceId, array $payload, callable $operation, bool $sensitive = false, int $ttlMinutes = 1440): HttpResponse
    {
        return $this->process($request, $actorId, $workspaceId, $payload, $operation, $sensitive, $ttlMinutes);
    }

    /**
     * A file purge must commit its non-restorable marker before touching
     * storage. In that case the callback returns null, leaving the receipt
     * for the finishing transaction. A denied preparation commits its audit
     * entry without writing a success receipt.
     *
     * @param  callable(): (JsonResponse|Response|AuthorizationDenied|null)  $prepare
     * @param  array<string, mixed>|null  $payload
     */
    public function prepareTrashTransition(V1Request $request, callable $prepare, ?array $payload = null): JsonResponse|Response|null
    {
        $result = $this->process($request, (string) $request->actor()->id, workspace()->id, $payload ?? $request->validated(), $prepare, false, 1440);
        if ($result instanceof AuthorizationDenied) {
            throw $result;
        }

        return $result;
    }

    /**
     * @template TResponse of JsonResponse|Response|AuthorizationDenied|null
     *
     * @param  array<string, mixed>  $payload
     * @param  callable(): TResponse  $operation
     * @return TResponse
     */
    private function process(V1Request $request, string $actorId, string $workspaceId, array $payload, callable $operation, bool $sensitive, int $ttlMinutes): JsonResponse|Response|AuthorizationDenied|null
    {
        $key = $request->header('Idempotency-Key');
        if (! is_string($key) || ! preg_match('/^[A-Za-z0-9._~-]{1,128}$/D', $key)) {
            throw ValidationException::withMessages(['idempotency_key' => 'A valid Idempotency-Key header is required.']);
        }

        // Preserve the deployed Work scope and payload hashes for existing receipts.
        $scope = hash('sha256', json_encode([$actorId, $workspaceId, $request->method(), $request->path(), $key], JSON_THROW_ON_ERROR));
        $hash = hash('sha256', json_encode($this->canonicalize($payload), JSON_THROW_ON_ERROR));

        return DB::transaction(function () use ($scope, $hash, $operation, $sensitive, $ttlMinutes): JsonResponse|Response|AuthorizationDenied|null {
            if (DB::getDriverName() === 'pgsql'
                && ! DB::selectOne('SELECT pg_try_advisory_xact_lock(hashtextextended(?, 0)) AS acquired', [$scope])->acquired) {
                throw new ApiProblem(409, 'conflict', 'A request with this idempotency key is in progress.');
            }

            // On SQLite the first statement must acquire the writer lock.
            // Reading first would pin an older snapshot that cannot be upgraded
            // when a competing request commits its receipt.
            $record = DB::table('work_request_replays')->where('scope_hash', $scope);
            try {
                (clone $record)->where('expires_at', '<=', now())->delete();
            } catch (QueryException $exception) {
                if (DB::getDriverName() === 'sqlite' && in_array(((int) ($exception->errorInfo[1] ?? 0)) & 255, [5, 6], true)) {
                    throw new ApiProblem(409, 'conflict', 'A request could not claim this idempotency key. Retry with the same key.');
                }

                throw $exception;
            }

            $existing = $record->first();
            if ($existing) {
                if ($existing->payload_hash !== $hash) {
                    throw new ApiProblem(409, 'conflict', 'This idempotency key was already used with a different payload.');
                }

                $headers = json_decode($existing->headers ?? '{}', true, flags: JSON_THROW_ON_ERROR);
                $status = (int) $existing->status;

                // Integrations encrypted short-lived credentials before the
                // receipt recorded its format. A null header column marks that layout.
                $legacySensitive = $existing->headers === null && $sensitive;
                if ($legacySensitive) {
                    $headers['Cache-Control'] = 'no-store';
                }
                $body = $existing->encrypted_body || $legacySensitive
                    ? Crypt::decryptString($existing->body)
                    : $existing->body;

                /** @var TResponse&(JsonResponse|Response) $response */
                $response = $body === ''
                    ? new Response('', $status, $headers)
                    : new JsonResponse($body, $status, $headers, json: true);

                return $response;
            }

            $response = $operation();
            if ($response instanceof HttpResponse && $response->isSuccessful()) {
                $headers = [];
                foreach (self::HEADERS as $name) {
                    if ($response->headers->has($name)) {
                        $headers[$name] = $response->headers->all($name);
                    }
                }

                DB::table('work_request_replays')->insert([
                    'scope_hash' => $scope,
                    'payload_hash' => $hash,
                    'status' => $response->getStatusCode(),
                    'headers' => json_encode($headers, JSON_THROW_ON_ERROR),
                    'body' => $sensitive ? Crypt::encryptString((string) $response->getContent()) : $response->getContent(),
                    'encrypted_body' => $sensitive,
                    'expires_at' => now()->addMinutes($ttlMinutes),
                ]);
            }

            return $response;
        });
    }

    /**
     * Sort object fields recursively and preserve array order. A multipart
     * part contributes its bytes and client metadata, never its temporary path.
     *
     * @param  array<array-key, mixed>  $value
     * @return array<array-key, mixed>
     */
    private function canonicalize(array $value): array
    {
        if (! array_is_list($value)) {
            ksort($value);
        }

        return array_map(fn ($item) => match (true) {
            is_array($item) => $this->canonicalize($item),
            $item instanceof UploadedFile => $this->fingerprintFile($item),
            default => $item,
        }, $value);
    }

    /** @return array{sha256: string, name: string, media_type: string} */
    private function fingerprintFile(UploadedFile $file): array
    {
        $hash = hash_file('sha256', $file->getPathname());
        if ($hash === false) {
            throw new RuntimeException('Unable to fingerprint an uploaded file.');
        }

        return ['sha256' => $hash, 'name' => $file->getClientOriginalName(), 'media_type' => $file->getClientMimeType()];
    }
}
