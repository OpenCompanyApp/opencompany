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
use App\Models\IntegrationSetting;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Facades\DB;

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
        $query = $this->query($request, $provider_category, $provider, 'settings.read');
        $cursor = $request->cursor([
            'account_alias' => static fn (mixed $alias): bool => is_string($alias) && preg_match('/^[a-z0-9_]{0,32}$/D', $alias) === 1,
        ]);

        return new CursorResourceCollection(
            $query->orderBy('account_alias')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor),
            ProviderAccountResource::class,
        );
    }

    public function store(CreateProviderAccountRequest $request, string $workspace, string $provider, string $provider_category, IdempotentReplay $replay): JsonResponse
    {
        $query = $this->query($request, $provider_category, $provider);
        $alias = $request->validated('alias');

        return $replay->run($request, function () use ($query, $workspace, $provider, $alias): JsonResponse {
            Workspace::query()->lockForUpdate()->findOrFail($workspace);
            abort_if($query->where('account_alias', $alias)->exists(), 409, 'This account alias is already in use.');
            $setting = $this->accounts->createAccount($provider, $alias);

            return (new ProviderAccountResource($setting))->response()->setStatusCode(201);
        });
    }

    public function setDefault(EmptyRequest $request, string $workspace, string $provider, string $alias, string $provider_category): Response
    {
        $query = $this->query($request, $provider_category, $provider);
        DB::transaction(function () use ($query, $workspace, $provider, $alias): void {
            Workspace::query()->lockForUpdate()->findOrFail($workspace);
            $query->where('account_alias', $alias)->firstOrFail();
            $this->accounts->setDefaultAccount($provider, $alias);
        });

        return response()->noContent();
    }

    public function destroy(EmptyRequest $request, string $workspace, string $provider, string $alias, string $provider_category): Response
    {
        $query = $this->query($request, $provider_category, $provider);
        DB::transaction(function () use ($query, $workspace, $provider, $alias): void {
            Workspace::query()->lockForUpdate()->findOrFail($workspace);
            $query->where('account_alias', $alias)->firstOrFail();
            $this->accounts->deleteAccount($provider, $alias);
        });

        return response()->noContent();
    }

    /** @return Builder<IntegrationSetting> */
    private function query(V1Request $request, string $category, string $provider, string $action = 'settings.update'): Builder
    {
        $this->authorization->authorize($request->actor(), $action, workspace());
        $this->providers->definition($category, $provider);

        return IntegrationSetting::forWorkspace()->where('integration_id', $provider);
    }
}
