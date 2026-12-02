<?php

namespace App\Http\Controllers\Api\V1\WorkspaceAdmin;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Authorization\Application\ManagePolicyGrants;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\WorkspaceAdmin\IssuePolicyGrantRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\WorkspaceAdmin\PolicyGrantResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

/** Administrative access to policy grants within one agent's workspace. */
class PolicyGrantController
{
    public function __construct(
        private readonly ManagePolicyGrants $grants,
        private readonly AuthorizationService $authorization,
    ) {}

    public function index(CursorRequest $request, string $agent): CursorResourceCollection
    {
        $target = $this->grants->agent(workspace(), $agent);
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && Str::isUuid($id)]);
        $page = $this->grants->query(workspace(), $target)->orderByDesc('id')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, PolicyGrantResource::class);
    }

    public function show(EmptyRequest $request, string $agent, string $grant): PolicyGrantResource
    {
        $target = $this->grants->agent(workspace(), $agent);
        $record = $this->grants->query(workspace(), $target)->findOrFail($grant);
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());

        return new PolicyGrantResource($record);
    }

    public function store(IssuePolicyGrantRequest $request, string $agent): JsonResponse
    {
        $target = $this->grants->agent(workspace(), $agent);
        $grant = $this->grants->issue($request->actor(), workspace(), $target, $request->validated());

        return (new PolicyGrantResource($grant))->response()->setStatusCode(201);
    }

    public function destroy(EmptyRequest $request, string $agent, string $grant): Response
    {
        $target = $this->grants->agent(workspace(), $agent);
        $this->grants->revoke($request->actor(), workspace(), $target, $grant);

        return response()->noContent();
    }
}
