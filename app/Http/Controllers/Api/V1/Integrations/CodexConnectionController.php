<?php

namespace App\Http\Controllers\Api\V1\Integrations;

use App\Domain\Ai\Codex\CodexTokenStore;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Integrations\Application\ManageCodexConnection;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Integrations\CodexAttemptResource;
use App\Http\Resources\V1\Integrations\CodexConnectionResource;
use App\Http\Resources\V1\Integrations\CodexPollResource;
use Illuminate\Contracts\Cache\LockTimeoutException;
use Illuminate\Http\Client\HttpClientException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/** Manages shared installation credentials under the existing operator policy. */
class CodexConnectionController
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly ManageCodexConnection $connection,
    ) {}

    public function show(EmptyRequest $request): CodexConnectionResource
    {
        $this->authorize($request);

        return new CodexConnectionResource(CodexTokenStore::current());
    }

    public function start(EmptyRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $this->authorize($request);

        return $replay->run($request, function () use ($request): JsonResponse {
            try {
                $result = $this->connection->start($request->actor());
            } catch (HttpClientException) {
                throw ValidationException::withMessages(['codex' => 'Codex could not start device authorization.']);
            }

            return (new CodexAttemptResource($result))->response();
        }, sensitive: true, ttlMinutes: 15);
    }

    public function poll(EmptyRequest $request, string $workspace, string $attempt): CodexPollResource
    {
        $this->authorize($request);
        abort_unless(Str::isUuid($attempt), 404);
        try {
            $complete = $this->connection->poll($request->actor(), $attempt);
        } catch (LockTimeoutException) {
            abort(409, 'This device attempt is already being checked.');
        } catch (HttpClientException) {
            throw ValidationException::withMessages(['codex' => 'Codex rejected the device authorization attempt.']);
        }

        return new CodexPollResource($complete);
    }

    public function destroy(EmptyRequest $request): Response
    {
        $this->authorize($request);
        $this->connection->disconnect();

        return response()->noContent();
    }

    public function check(EmptyRequest $request): Response
    {
        $this->authorize($request);
        try {
            $success = $this->connection->probe()->successful();
        } catch (\RuntimeException|HttpClientException) {
            $success = false;
        }

        if (! $success) {
            throw ValidationException::withMessages(['codex' => 'Could not verify the Codex connection.']);
        }

        return response()->noContent();
    }

    private function authorize(EmptyRequest $request): void
    {
        // The Codex token store is instance-wide. A tenant admin must never
        // replace it solely by administering one member workspace.
        $this->authorization->authorize($request->actor(), 'settings.diagnostics.platform', workspace());
    }
}
