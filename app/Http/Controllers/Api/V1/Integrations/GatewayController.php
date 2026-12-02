<?php

namespace App\Http\Controllers\Api\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Integrations\Application\ManageAiGateway;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Integrations\GatewayKeyListRequest;
use App\Http\Requests\V1\Integrations\GatewaySettingsRequest;
use App\Http\Requests\V1\Integrations\IssueGatewayKeyRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Integrations\GatewayKeyResource;
use App\Http\Resources\V1\Integrations\GatewaySettingsResource;
use App\Http\Resources\V1\Integrations\IssuedGatewayKeyResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

/** V1 workspace gateway administration. Inference uses the existing gateway API. */
class GatewayController
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly ManageAiGateway $gateway,
    ) {}

    public function settings(EmptyRequest $request): GatewaySettingsResource
    {
        $this->authorize($request);

        return new GatewaySettingsResource($this->gateway->settings());
    }

    public function updateSettings(GatewaySettingsRequest $request): GatewaySettingsResource
    {
        $this->authorize($request);

        return new GatewaySettingsResource($this->gateway->updateSettings($request->validated()));
    }

    public function index(GatewayKeyListRequest $request): CursorResourceCollection
    {
        $this->authorize($request);
        $cursor = $request->cursor([
            'created_at' => static fn (mixed $value): bool => is_string($value)
                && preg_match('/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/D', $value) === 1,
            'id' => static fn (mixed $value): bool => is_string($value) && Str::isUuid($value),
        ]);

        return new CursorResourceCollection(
            $this->gateway->keys($request->boolean('include_revoked'))
                ->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor),
            GatewayKeyResource::class,
        );
    }

    public function store(IssueGatewayKeyRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $this->authorize($request);

        return $replay->run($request, fn () => (new IssuedGatewayKeyResource(
            $this->gateway->issue($request->actor(), $request->validated()),
        ))->response(), sensitive: true);
    }

    public function destroy(EmptyRequest $request, string $workspace, string $key): Response
    {
        $this->authorize($request);
        abort_unless(Str::isUuid($key), 404);
        $this->gateway->revoke($request->actor(), $key);

        return response()->noContent();
    }

    private function authorize(V1Request $request): void
    {
        $this->authorization->authorize($request->actor(), 'ai_gateway.manage', workspace());
    }
}
