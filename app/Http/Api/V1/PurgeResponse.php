<?php

namespace App\Http\Api\V1;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Trash\Application\GovernedPurge;
use App\Domain\Trash\Application\PurgeArea;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Trash\PendingActionResource;
use App\Models\ApprovalRequest;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** Maps a governed trash command to the shared v1 202 or 204 contract. */
final class PurgeResponse
{
    public function __construct(private GovernedPurge $purges, private IdempotentReplay $replay) {}

    public function run(EmptyRequest $request, PurgeArea $area, string $id): Response|JsonResponse
    {
        $workspace = workspace();
        $result = $this->replay->prepareTrashTransition($request, function () use ($request, $workspace, $area, $id): JsonResponse|Response|AuthorizationDenied|null {
            $approval = $this->purges->request($request->actor(), $workspace, $area, $id);
            if ($approval instanceof ApprovalRequest) {
                return (new PendingActionResource($approval))->response()->setStatusCode(202);
            }

            return $approval === null && $area !== PurgeArea::Files ? response()->noContent() : $approval;
        });

        if ($result !== null) {
            return $result;
        }

        return $this->replay->run($request, function () use ($request, $workspace, $id): Response {
            $this->purges->finishDirectFile($request->actor(), $workspace, $id);

            return response()->noContent();
        });
    }
}
