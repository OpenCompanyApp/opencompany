<?php

namespace App\Http\Controllers\Api\V1\WorkspaceAdmin;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Collaboration\Application\ManageWorkspaceInvitations;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\WorkspaceAdmin\IssueInvitationRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\WorkspaceAdmin\InvitationResource;
use App\Http\Resources\V1\WorkspaceAdmin\IssuedInvitationResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

/** Admin-side invitation management. Public token lookup and acceptance live in M1's invitation API. */
class InvitationController
{
    public function __construct(
        private readonly ManageWorkspaceInvitations $invitations,
        private readonly AuthorizationService $authorization,
    ) {}

    public function index(CursorRequest $request): CursorResourceCollection
    {
        $this->authorization->authorize($request->actor(), 'settings.read', workspace());
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && Str::isUuid($id)]);
        $page = $this->invitations->pending(workspace())->orderBy('id')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, InvitationResource::class);
    }

    public function store(IssueInvitationRequest $request): JsonResponse
    {
        $invitation = $this->invitations->issue(
            $request->actor(),
            workspace(),
            $request->validated('email'),
            $request->validated('role', 'member'),
        );

        return (new IssuedInvitationResource($invitation))->response()
            ->setStatusCode(201)->header('Cache-Control', 'no-store');
    }

    public function destroy(EmptyRequest $request, string $invitation): Response
    {
        $this->invitations->revoke($request->actor(), workspace(), $invitation);

        return response()->noContent();
    }
}
