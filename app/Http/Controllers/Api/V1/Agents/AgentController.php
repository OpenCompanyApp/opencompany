<?php

namespace App\Http\Controllers\Api\V1\Agents;

use App\Domain\Agents\Application\CreateAgent;
use App\Domain\Agents\Application\ManageWorkspaceAgent;
use App\Domain\Agents\Application\Queries\AgentDetailQuery;
use App\Events\AgentChanged;
use App\Domain\Work\Application\WorkVisibility;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Agents\CreateAgentRequest;
use App\Http\Requests\V1\Agents\UpdateAgentRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Agents\AgentModelsResource;
use App\Http\Resources\V1\Agents\AgentOverviewResource;
use App\Services\Ai\ModelCatalog;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Facades\DB;
use Illuminate\Validation\ValidationException;
use InvalidArgumentException;
use App\Domain\Agents\Application\ListWorkspaceAgents;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Resources\V1\Agents\AgentResource;
use App\Http\Resources\V1\CursorResourceCollection;

/** Versioned, member-scoped agent management. The resolver binds the path workspace before this controller. */
class AgentController
{
    /** Return a cursor page of authorized workspace agents, ordered by name and ID. */
    public function index(
        CursorRequest $request,
        AuthorizationService $authorization,
        ListWorkspaceAgents $agents,
        WorkVisibility $work,
    ): CursorResourceCollection {
        $workspace = workspace();
        $authorization->authorize($request->actor(), 'agent.read', $workspace, workspace: $workspace);
        $cursor = $request->cursor([
            'name' => fn ($name) => is_string($name) && mb_strlen($name) <= 255,
            'id' => fn ($id) => is_string($id) && $id !== '' && mb_strlen($id) <= 255,
        ]);
        $page = $agents->query($workspace)->cursorPaginate($request->limit(), ['users.*'], 'cursor', $cursor);

        $work->projectAgentReferences($request->actor(), $workspace, ...$page->items());

        return new CursorResourceCollection($page, AgentResource::class);
    }

    /** Read the canonical record from the roster's workspace. */
    public function show(EmptyRequest $request, string $workspace, string $agent, ManageWorkspaceAgent $agents, AuthorizationService $authorization, WorkVisibility $work): AgentResource
    {
        $target = $agents->find(workspace(), $agent);
        $authorization->authorize($request->actor(), 'agent.read', $target, workspace: workspace());

        $work->projectAgentReferences($request->actor(), workspace(), $target);

        return new AgentResource($target);
    }

    /** Return related settings and task previews for the authorized agent. */
    public function overview(EmptyRequest $request, string $workspace, string $agent, AgentDetailQuery $query, AuthorizationService $authorization): AgentOverviewResource
    {
        $tenant = workspace();
        $authorization->authorize($request->actor(), 'agent.read', $tenant, workspace: $tenant);

        return new AgentOverviewResource($query->handle($tenant, $agent, $request->actor()));
    }

    /** Use the installed providers to populate the agent model picker. */
    public function models(EmptyRequest $request, ModelCatalog $models, AuthorizationService $authorization): AgentModelsResource
    {
        $tenant = workspace();
        $authorization->authorize($request->actor(), 'agent.read', $tenant, workspace: $tenant);

        return new AgentModelsResource($models->enabledModels($tenant->id));
    }

    /** Provision an agent after resolving a supplied manager in the path workspace. */
    public function store(CreateAgentRequest $request, ManageWorkspaceAgent $agents, CreateAgent $create, IdempotentReplay $replay): JsonResponse
    {
        $tenant = workspace();
        $actor = $request->actor();
        $input = $request->agentInput();
        abort_if($input->managerId !== null && ! $agents->hasParticipant($tenant, $input->managerId), 404);

        $agents->authorizeCreation($tenant, $actor, $input);

        return $replay->run($request, function () use ($tenant, $actor, $input, $create): JsonResponse {
            try {
                $agent = $create->handle($tenant, $actor, $input);
            } catch (InvalidArgumentException $exception) {
                throw ValidationException::withMessages(['brain' => $exception->getMessage()]);
            }

            // Subscribers must read a committed agent, and a replay must never publish another change.
            DB::afterCommit(fn () => safeBroadcast(new AgentChanged($agent), 'agent created'));

            return (new AgentResource($agent))->response()->setStatusCode(201);
        });
    }

    /** Apply profile edits, requiring the separate admin decision for reassignments. */
    public function update(UpdateAgentRequest $request, string $workspace, string $agent, ManageWorkspaceAgent $agents, WorkVisibility $work): AgentResource
    {
        $tenant = workspace();
        $manager = $request->validated('manager_id');
        abort_if($manager !== null && ! $agents->hasParticipant($tenant, $manager), 404);
        if ($manager === $agent) {
            throw ValidationException::withMessages(['manager_id' => 'An agent cannot manage itself.']);
        }

        try {
            $updated = $agents->update($tenant, $request->actor(), $agent, $request->changes());
        } catch (InvalidArgumentException $exception) {
            throw ValidationException::withMessages(['brain' => $exception->getMessage()]);
        }

        safeBroadcast(new AgentChanged($updated), 'agent updated');

        $work->projectAgentReferences($request->actor(), $tenant, $updated);

        return new AgentResource($updated);
    }

    /** Delete the agent through the same lifecycle service as the legacy surface. */
    public function destroy(EmptyRequest $request, string $workspace, string $agent, ManageWorkspaceAgent $agents): Response
    {
        $target = $agents->find(workspace(), $agent);
        $agents->delete(workspace(), $request->actor(), $agent);
        safeBroadcast(new AgentChanged($target), 'agent deleted');

        return response()->noContent();
    }
}
