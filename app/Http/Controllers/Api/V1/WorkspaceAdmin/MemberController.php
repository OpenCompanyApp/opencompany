<?php

namespace App\Http\Controllers\Api\V1\WorkspaceAdmin;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Collaboration\Application\ManageWorkspaceMembers;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\WorkspaceAdmin\UpdateMemberRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\WorkspaceAdmin\MemberResource;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

/** Exposes the human roster and authorizes edits through the membership policy. */
class MemberController
{
    public function __construct(
        private readonly ManageWorkspaceMembers $members,
        private readonly AuthorizationService $authorization,
    ) {}

    public function index(CursorRequest $request): CursorResourceCollection
    {
        $this->authorization->authorize($request->actor(), 'workspace.read', workspace());
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && Str::isUuid($id)]);
        $page = $this->members->query(workspace())->orderBy('id')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, MemberResource::class);
    }

    public function show(EmptyRequest $request, string $workspaceId, string $member): MemberResource
    {
        $this->authorization->authorize($request->actor(), 'workspace.read', workspace());

        return new MemberResource($this->members->query(workspace())->findOrFail($member));
    }

    public function update(UpdateMemberRequest $request, string $workspaceId, string $member): MemberResource
    {
        return new MemberResource($this->members->updateRole($request->actor(), workspace(), $member, $request->validated('role')));
    }

    public function destroy(EmptyRequest $request, string $workspaceId, string $member): Response
    {
        $this->members->remove($request->actor(), workspace(), $member);

        return response()->noContent();
    }
}
