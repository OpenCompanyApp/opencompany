<?php

namespace App\Http\Controllers\Api\V1;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Collaboration\Application\ProvisionWorkspace;
use App\Http\Requests\V1\CreateWorkspaceRequest;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\WorkspaceResource;
use App\Http\Resources\V1\WorkspaceSummaryResource;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Str;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/** Workspace discovery and creation. A path workspace is resolved before show runs. */
class WorkspaceController
{
    public function index(CursorRequest $request): CursorResourceCollection
    {
        $cursor = $request->cursor(['workspaces.id' => fn ($id) => is_string($id) && Str::isUuid($id)]);
        $page = $request->actor()->workspaces()
            ->orderBy('workspaces.id')
            ->cursorPaginate($request->limit(), ['workspaces.*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, WorkspaceSummaryResource::class);
    }

    public function store(CreateWorkspaceRequest $request, ProvisionWorkspace $workspaces): JsonResponse
    {
        $owner = $request->actor();
        abort_unless($owner->isHuman(), 403);
        $name = $request->validated('name');
        $slug = $request->validated('slug') ?? (Str::limit(Str::slug($name), 255, '') ?: 'workspace');

        try {
            $workspace = $workspaces->create(
                owner: $owner,
                name: $name,
                slug: rtrim($slug, '-'),
                icon: $request->validated('icon', 'ph:buildings'),
                color: $request->validated('color', 'neutral'),
            );
        } catch (UniqueConstraintViolationException $failure) {
            throw new ConflictHttpException('A workspace with this slug already exists.', $failure);
        }

        return (new WorkspaceSummaryResource($workspace))->response()->setStatusCode(201);
    }

    public function show(EmptyRequest $request, AuthorizationService $authorization): WorkspaceResource
    {
        $workspace = workspace();
        $authorization->authorize($request->actor(), 'workspace.read', $workspace, workspace: $workspace);

        return new WorkspaceResource($workspace);
    }
}
