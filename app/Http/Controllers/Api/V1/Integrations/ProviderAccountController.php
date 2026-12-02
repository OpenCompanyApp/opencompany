<?php

namespace App\Http\Controllers\Api\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Integrations\Application\ManageIntegrationSettings;
use App\Domain\Integrations\Application\ManageProviderSettings;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Integrations\CreateProviderAccountRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Integrations\ProviderAccountResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** Exposes workspace-local aliases for the configured provider catalog. */
class ProviderAccountController
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly ManageProviderSettings $providers,
        private readonly ManageIntegrationSettings $accounts,
    ) {}

    public function index(CursorRequest $request, string $workspace, string $provider, string $provider_category): CursorResourceCollection
    {
        $this->authorize($request, $provider_category, $provider, 'settings.read');
        $cursor = $request->cursor([
            'account_alias' => static fn (mixed $alias): bool => is_string($alias) && preg_match('/^[a-z0-9_]{0,32}$/D', $alias) === 1,
        ]);

        return new CursorResourceCollection(
            $this->accounts->accounts($provider)->orderBy('account_alias')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor),
            ProviderAccountResource::class,
        );
    }

    public function store(CreateProviderAccountRequest $request, string $workspace, string $provider, string $provider_category, IdempotentReplay $replay): JsonResponse
    {
        $this->authorize($request, $provider_category, $provider);
        $alias = $request->validated('alias');

        return $replay->run($request, fn () => (new ProviderAccountResource(
            $this->accounts->createNamedAccount($provider, $alias),
        ))->response()->setStatusCode(201));
    }

    public function setDefault(EmptyRequest $request, string $workspace, string $provider, string $alias, string $provider_category): Response
    {
        $this->authorize($request, $provider_category, $provider);
        $this->accounts->changeNamedAccount($provider, $alias, delete: false);

        return response()->noContent();
    }

    public function destroy(EmptyRequest $request, string $workspace, string $provider, string $alias, string $provider_category): Response
    {
        $this->authorize($request, $provider_category, $provider);
        $this->accounts->changeNamedAccount($provider, $alias, delete: true);

        return response()->noContent();
    }

    private function authorize(V1Request $request, string $category, string $provider, string $action = 'settings.update'): void
    {
        $this->authorization->authorize($request->actor(), $action, workspace());
        $this->providers->definition($category, $provider);
    }
}
