<?php

namespace App\Http\Controllers\Api\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Integrations\Application\ManageMemorySettings;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Integrations\CatalogCursorRequest;
use App\Http\Requests\V1\Integrations\MemorySettingsRequest;
use App\Http\Requests\V1\Integrations\PullOllamaModelRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Integrations\MemoryModelResource;
use App\Http\Resources\V1\Integrations\MemoryProviderResource;
use App\Http\Resources\V1\Integrations\MemorySettingsResource;
use App\Http\Resources\V1\Integrations\OllamaStatusResource;
use App\Services\Ai\ModelCatalog;
use App\Services\Ai\ModelRuntimeCatalog;
use Symfony\Component\HttpFoundation\StreamedResponse;

/** Memory model configuration and the configured local runtime's SSE stream. */
class MemoryController
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly ManageMemorySettings $settings,
        private readonly ModelRuntimeCatalog $runtime,
    ) {}

    public function show(EmptyRequest $request): MemorySettingsResource
    {
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());

        return new MemorySettingsResource($this->settings->read());
    }

    public function update(MemorySettingsRequest $request): MemorySettingsResource
    {
        $this->authorization->authorize($request->actor(), 'settings.update', workspace());

        $this->settings->update($request->validated());

        return new MemorySettingsResource($this->settings->read());
    }

    /** Includes installation-configured providers alongside workspace credentials. */
    public function summaryProviders(CatalogCursorRequest $request, ModelCatalog $models): CursorResourceCollection
    {
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());

        return new CursorResourceCollection($request->page($models->providerOptions(workspace()->id)), MemoryProviderResource::class);
    }

    public function embeddingModels(CatalogCursorRequest $request): CursorResourceCollection
    {
        $this->authorization->authorize($request->actor(), 'workspace.read', workspace());

        return new CursorResourceCollection($request->page($this->runtime->embeddingModels()), MemoryModelResource::class);
    }

    public function rerankingModels(CatalogCursorRequest $request): CursorResourceCollection
    {
        $this->authorization->authorize($request->actor(), 'workspace.read', workspace());

        return new CursorResourceCollection($request->page($this->runtime->rerankingModels()), MemoryModelResource::class);
    }

    public function ollamaStatus(EmptyRequest $request): OllamaStatusResource
    {
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());

        return new OllamaStatusResource($this->runtime->ollamaStatus());
    }

    /** Streaming starts after authorization and validation have completed. */
    public function pull(PullOllamaModelRequest $request): StreamedResponse
    {
        $this->authorization->authorize($request->actor(), 'settings.update', workspace());

        return $this->runtime->pullOllamaModel($request->validated('model'), redactErrors: true);
    }
}
