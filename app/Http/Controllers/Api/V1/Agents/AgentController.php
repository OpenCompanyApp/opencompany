<?php

namespace App\Http\Controllers\Api\V1\Agents;

use App\Domain\Agents\Application\ListWorkspaceAgents;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Resources\V1\Agents\AgentResource;
use App\Http\Resources\V1\CursorResourceCollection;

/** Versioned, member-scoped agent reads. The resolver binds the path workspace before this controller. */
class AgentController
{
    /** Return a cursor page of authorized workspace agents, ordered by name and ID. */
    public function index(
        CursorRequest $request,
        AuthorizationService $authorization,
        ListWorkspaceAgents $agents,
    ): CursorResourceCollection {
        $workspace = workspace();
        $authorization->authorize($request->actor(), 'agent.read', $workspace, workspace: $workspace);
        $cursor = $request->cursor([
            'name' => fn ($name) => is_string($name) && mb_strlen($name) <= 255,
            'id' => fn ($id) => is_string($id) && $id !== '' && mb_strlen($id) <= 255,
        ]);
        $page = $agents->query($workspace)->cursorPaginate($request->limit(), ['users.*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, AgentResource::class);
    }
}
