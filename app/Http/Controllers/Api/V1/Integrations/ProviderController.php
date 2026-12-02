<?php

namespace App\Http\Controllers\Api\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Integrations\Application\ManageProviderSettings;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Integrations\CatalogCursorRequest;
use App\Http\Requests\V1\Integrations\ProviderAccountRequest;
use App\Http\Requests\V1\Integrations\ProviderSettingsRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Integrations\ProviderResource;
use App\Services\Integrations\IntegrationConnectionTester;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Http\Response;
use Illuminate\Validation\ValidationException;

/** Workspace provider credentials and connection checks over app-owned catalogs. */
class ProviderController
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly ManageProviderSettings $providers,
        private readonly IntegrationConnectionTester $tester,
    ) {}

    /** Providers come from a finite catalog and use the same cursor contract as stored collections. */
    public function index(CatalogCursorRequest $request, string $workspace, string $provider_category): CursorResourceCollection
    {
        $this->authorize($request, 'settings.read');

        return new CursorResourceCollection($request->page($this->providers->list($provider_category)), ProviderResource::class);
    }

    public function show(ProviderAccountRequest $request, string $workspace, string $provider, string $provider_category): ProviderResource
    {
        $this->authorize($request, 'settings.read');

        return new ProviderResource($this->providers->describe($provider_category, $provider, $request->validated('account')));
    }

    public function update(ProviderSettingsRequest $request, string $workspace, string $provider, string $provider_category): ProviderResource
    {
        $this->providers->save(
            $provider,
            $request->validated('enabled') === null ? null : (bool) $request->validated('enabled'),
            $request->validated('config', []),
            $request->validated('account'),
        );

        return new ProviderResource($this->providers->describe($provider_category, $provider, $request->validated('account')));
    }

    public function check(ProviderSettingsRequest $request, string $workspace, string $provider, string $provider_category): Response
    {
        $config = $request->validated('config', []);
        $account = $request->validated('account');
        $this->providers->describe($provider_category, $provider, $account);
        $data = $config + ['account' => $account];
        if ($provider_category === 'ai-models') {
            $data['apiKey'] = $config['api_key'] ?? null;
            $data['defaultModel'] = $config['default_model'] ?? null;
        }

        // Older connection testers consume Request. Pass only validated fields,
        // never the original request or its query string.
        $input = Request::create('/', 'POST', $data);
        $result = $provider_category === 'ai-models'
            ? $this->tester->testAiProvider($input, $provider)
            : $this->tester->test($input, $provider);

        if (! $result->success) {
            throw ValidationException::withMessages(['config' => 'Could not verify the provider configuration.']);
        }

        return response()->noContent();
    }

    public function refresh(EmptyRequest $request, string $workspace, string $provider, IdempotentReplay $replay): JsonResponse
    {
        $this->authorize($request);
        $this->providers->definition('ai-models', $provider);
        if ($provider === 'codex') {
            $this->authorization->authorize($request->actor(), 'settings.diagnostics.platform', workspace());
        }

        return $replay->run($request, function () use ($provider): JsonResponse {
            try {
                $models = $this->providers->refreshModels($provider);
            } catch (\Exception) {
                $models = [];
            }

            if ($models === []) {
                throw ValidationException::withMessages(['provider' => 'The provider did not return any models.']);
            }

            $result = $this->providers->describe('ai-models', $provider);
            $result['definition']['models'] = $models;

            return (new ProviderResource($result))->response();
        });
    }

    private function authorize(V1Request $request, string $action = 'settings.update'): void
    {
        $this->authorization->authorize($request->actor(), $action, workspace());
    }
}
