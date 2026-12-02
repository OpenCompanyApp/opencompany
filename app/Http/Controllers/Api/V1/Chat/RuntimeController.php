<?php

namespace App\Http\Controllers\Api\V1\Chat;

use App\Domain\Authorization\Application\AuthorizationScopes;
use App\Domain\Chat\Application\Channels;
use App\Domain\Chat\Application\ConversationRuntime;
use App\Domain\Work\Application\ManageTasks;
use App\Http\Requests\V1\Chat\StatusRequest;
use App\Http\Requests\V1\Chat\ChatCursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Chat\ApprovalCardResource;
use App\Http\Resources\V1\Chat\ResponseTaskResource;
use App\Http\Resources\V1\Chat\StatusResource;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Services\WorkspaceStatusService;
use Illuminate\Http\Response;

/** Channel-bound response progress, cancellation and status for chat. */
class RuntimeController
{
    public function __construct(private readonly Channels $channels, private readonly ConversationRuntime $runtime) {}

    public function index(ChatCursorRequest $request, string $workspace, string $channel): CursorResourceCollection
    {
        $channel = $this->channels->resolve($request->actor(), $channel);
        $cursor = $request->byCreatedAt();
        $page = $this->runtime->responseTasks($channel)
            ->with(['steps', 'agent'])
            ->orderByDesc('created_at')->orderByDesc('id')
            ->cursorPaginate($request->limit(), cursor: $cursor);

        return new CursorResourceCollection($page, ResponseTaskResource::class);
    }

    public function approvals(ChatCursorRequest $request, string $workspace, string $channel): CursorResourceCollection
    {
        $resolved = $this->channels->resolve($request->actor(), $channel);
        $page = $this->runtime->approvalCards($resolved)->with('requester')
            ->orderByDesc('created_at')->orderByDesc('id')
            ->cursorPaginate($request->limit(), cursor: $request->byCreatedAt());

        return new CursorResourceCollection($page, ApprovalCardResource::class);
    }

    public function cancel(EmptyRequest $request, string $workspace, string $channel, string $task, ManageTasks $tasks): Response
    {
        $resolved = $this->channels->resolve($request->actor(), $channel, 'channel.post');
        $this->runtime->cancel($resolved, $task, $tasks);

        return response()->noContent();
    }

    public function status(StatusRequest $request, WorkspaceStatusService $service, AuthorizationScopes $scopes): StatusResource
    {
        $channel = $request->validated('channel_id');
        if ($channel !== null) {
            $this->channels->resolve($request->actor(), $channel);
        }
        $visible = $scopes->readableChannels($request->actor(), workspace())->select('channels.id');

        return new StatusResource($service->gather(workspace()->id, $channel, readableChannels: $visible));
    }
}
