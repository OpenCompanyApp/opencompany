<?php

namespace App\Http\Controllers\Api\V1\People;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\People\Application\UpdatePresence;
use App\Domain\People\Application\WorkspacePeople;
use App\Http\Requests\V1\People\UpdatePresenceRequest;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\People\PersonResource;
use Illuminate\Http\Response;

/** Reads the workspace's human directory and accepts the signed-in member's presence. */
class PersonController
{
    public function __construct(
        private WorkspacePeople $people,
        private AuthorizationService $authorization,
    ) {}

    /** Return a cursor page of human members with a stable ordering. */
    public function index(CursorRequest $request): CursorResourceCollection
    {
        $workspace = workspace();
        $this->authorization->authorize($request->actor(), 'workspace.read', $workspace, workspace: $workspace);
        $cursor = $request->cursor([
            'name' => fn ($name) => is_string($name) && mb_strlen($name) <= 255,
            'id' => fn ($id) => is_string($id) && $id !== '' && mb_strlen($id) <= 255,
        ]);

        return new CursorResourceCollection(
            $this->people->query($workspace)->cursorPaginate($request->limit(), ['users.*'], 'cursor', $cursor),
            PersonResource::class,
        );
    }

    /** Resolve membership within the path workspace before serializing profile data. */
    public function show(EmptyRequest $request, string $workspace, string $person): PersonResource
    {
        $tenant = workspace();
        $this->authorization->authorize($request->actor(), 'workspace.read', $tenant, workspace: $tenant);

        return new PersonResource($this->people->query($tenant)->findOrFail($person));
    }

    /** Only the caller can report their activity. The route resolves workspace membership first. */
    public function presence(UpdatePresenceRequest $request, UpdatePresence $presence): Response
    {
        $presence->handle($request->actor(), $request->validated('presence'));

        return response()->noContent();
    }
}
