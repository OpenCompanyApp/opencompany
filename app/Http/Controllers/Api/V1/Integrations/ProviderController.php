<?php

namespace App\Http\Controllers\Api\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Integrations\Application\ManageProviderSettings;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Integrations\CatalogCursorRequest;
use App\Http\Requests\V1\Integrations\ProviderAccountRequest;
use App\Http\Requests\V1\Integrations\ProviderSettingsRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Integrations\ProviderResource;
use App\Services\Integrations\IntegrationConnectionTester;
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
        $this->authorize($request);
        $definitions = $this->providers->definitions($provider_category);
        $items = array_map(fn (string $id) => $this->providers->describe($provider_category, $id), array_keys($definitions));

        return new CursorResourceCollection($request->page($items), ProviderResource::class);
    }

    public function show(ProviderAccountRequest $request, string $workspace, string $provider, string $provider_category): ProviderResource
    {
        $this->authorize($request);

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
        $data = $config + ['account' => $request->validated('account')];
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

    public function refresh(EmptyRequest $request, string $workspace, string $provider): ProviderResource
    {
        $this->authorize($request);
        $this->providers->definition('ai-models', $provider);
        if ($provider === 'codex') {
            $this->authorization->authorize($request->actor(), 'settings.diagnostics.platform', workspace());
        }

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

        return new ProviderResource($result);
    }

    private function authorize(V1Request $request): void
    {
        $this->authorization->authorize($request->actor(), 'settings.update', workspace());
    }
}
