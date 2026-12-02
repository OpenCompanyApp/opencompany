<?php

namespace App\Http\Controllers\Api\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Integrations\Application\ManageMcpServers;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Integrations\McpDefinitionRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Integrations\McpServerResource;
use Illuminate\Http\Response;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/** Workspace MCP administration over the app-owned registration service. */
class McpServerController
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly ManageMcpServers $servers,
    ) {}

    public function index(CursorRequest $request): CursorResourceCollection
    {
        $this->authorize($request);
        $cursor = $request->cursor([
            'name' => static fn (mixed $value): bool => is_string($value) && mb_strlen($value) <= 255 && ! str_contains($value, "\0"),
            'id' => static fn (mixed $value): bool => is_string($value) && Str::isUuid($value),
        ]);

        return new CursorResourceCollection(
            $this->servers->query()->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor),
            McpServerResource::class,
        );
    }

    public function show(EmptyRequest $request, string $server): McpServerResource
    {
        $this->authorize($request);

        return new McpServerResource($this->servers->find($server));
    }

    public function store(McpDefinitionRequest $request): McpServerResource
    {
        $this->authorize($request);
        $result = $this->servers->register($request->validated());

        return new McpServerResource($result['server'], ! isset($result['warning']));
    }

    public function update(McpDefinitionRequest $request, string $server): McpServerResource
    {
        $this->authorize($request);

        return new McpServerResource($this->servers->updateDefinition($server, $request->validated(), preserveLegacyMasks: false));
    }

    public function destroy(EmptyRequest $request, string $server): Response
    {
        $this->authorize($request);
        $this->servers->delete($server);

        return response()->noContent();
    }

    /** Test saved settings with optional overrides; credentials are never echoed. */
    public function check(McpDefinitionRequest $request, string $server): Response
    {
        $this->authorize($request);
        $result = $this->servers->testConnection($server, $request->validated());
        $this->validateConnection($result['success']);

        return response()->noContent();
    }

    /** Test a draft without persisting it in the workspace. */
    public function checkDraft(McpDefinitionRequest $request): Response
    {
        $this->authorize($request);
        $result = $this->servers->testUnsavedConnection($request->validated());
        $this->validateConnection($result['success']);

        return response()->noContent();
    }

    /** Replace the cached tool list and return the updated definition. */
    public function discover(EmptyRequest $request, string $server): McpServerResource
    {
        $this->authorize($request);
        $this->servers->find($server);

        try {
            $this->servers->refreshTools($server);
        } catch (\RuntimeException) {
            throw ValidationException::withMessages(['url' => 'Could not discover tools on the MCP server.']);
        }

        return new McpServerResource($this->servers->find($server));
    }

    /** The directory and discovery data are available only to workspace admins. */
    private function authorize(V1Request $request): void
    {
        $this->authorization->authorize($request->actor(), 'settings.update', workspace());
    }

    private function validateConnection(bool $success): void
    {
        if (! $success) {
            // The upstream exception can include a URL or an echoed credential.
            throw ValidationException::withMessages(['url' => 'Could not connect to the MCP server.']);
        }
    }
}
