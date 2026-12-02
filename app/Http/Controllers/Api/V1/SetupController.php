<?php

namespace App\Http\Controllers\Api\V1;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Accounts\Application\HumanAccounts;
use App\Domain\Collaboration\Application\BootstrapWorkspace;
use App\Http\Api\V1\ApiProblem;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\SetupRequest;
use App\Http\Resources\V1\SetupResource;
use App\Http\Resources\V1\WorkspaceEntryResource;
use Illuminate\Http\JsonResponse;
use Symfony\Component\HttpKernel\Exception\AccessDeniedHttpException;

/** Exposes first-run status and provisions the initial human and workspace. */
class SetupController
{
    public function show(EmptyRequest $request, HumanAccounts $accounts): SetupResource
    {
        return new SetupResource($accounts->setupRequired());
    }

    public function store(SetupRequest $request, BootstrapWorkspace $bootstrap, AccountSessions $sessions): JsonResponse
    {
        try {
            [$user, $workspace] = $bootstrap->create(
                $request->validated('name'),
                $request->validated('email'),
                $request->validated('password'),
                $request->validated('workspace_name'),
            );
        } catch (AccessDeniedHttpException $failure) {
            // The domain service rechecks under lock after FormRequest validation.
            throw new ApiProblem(403, 'setup_complete', $failure->getMessage());
        }

        $sessions->start($request, $user);

        return (new WorkspaceEntryResource($user, $workspace))->response()->setStatusCode(201);
    }
}
