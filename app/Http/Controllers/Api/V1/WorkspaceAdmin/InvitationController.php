<?php

namespace App\Http\Controllers\Api\V1\WorkspaceAdmin;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Collaboration\Application\ManageWorkspaceInvitations;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\WorkspaceAdmin\IssueInvitationRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\WorkspaceAdmin\InvitationResource;
use App\Http\Resources\V1\WorkspaceAdmin\IssuedInvitationResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Facades\Crypt;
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

    /** Replay an issuance without writing the bearer link into the receipt store in plaintext. */
    public function store(IssueInvitationRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $actor = $request->actor();
        $workspace = workspace();
        $role = $request->validated('role', 'member');
        $this->invitations->authorizeIssuance($actor, $workspace, $role);

        $receipt = $replay->run($request, function () use ($request, $actor, $workspace, $role): JsonResponse {
            $invitation = $this->invitations->issue($actor, $workspace, $request->validated('email'), $role);
            $result = (new IssuedInvitationResource($invitation))->response();

            return new JsonResponse(['encrypted_result' => Crypt::encryptString((string) $result->getContent())], 201);
        });

        return new JsonResponse(
            Crypt::decryptString($receipt->getData(true)['encrypted_result']),
            201,
            ['Cache-Control' => 'no-store'],
            json: true,
        );
    }

    public function destroy(EmptyRequest $request, string $workspaceId, string $invitation): Response
    {
        $this->invitations->revoke($request->actor(), workspace(), $invitation);

        return response()->noContent();
    }
}
