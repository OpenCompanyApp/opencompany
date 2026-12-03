<?php

namespace App\Http\Api\V1;

use App\Domain\Authorization\Application\AuthorizationDenied;
use App\Domain\Authorization\Application\OnBehalfOf;
use App\Domain\Trash\Application\GovernedTrash;
use App\Domain\Trash\Application\TrashArea;
use App\Domain\Work\Application\WorkVisibility;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Trash\PendingActionResource;
use App\Models\ApprovalRequest;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** Maps a live resource DELETE to the v1 pending action or bodyless response. */
final class TrashResponse
{
    public function __construct(
        private GovernedTrash $trash,
        private IdempotentReplay $replay,
        private WorkVisibility $visibility,
        private OnBehalfOf $onBehalfOf,
    ) {}

    /** A key replays the original success, even after the target has moved to trash. */
    public function run(EmptyRequest $request, TrashArea $area, string $id, ?string $tableId = null): Response|JsonResponse
    {
        $actor = $request->actor();
        $workspace = workspace();
        $operation = function () use ($actor, $workspace, $area, $id, $tableId): Response|JsonResponse|AuthorizationDenied {
            $result = $this->trash->request($actor, $workspace, $area, $id, $tableId);

            return match (true) {
                $result instanceof AuthorizationDenied => $result,
                $result instanceof ApprovalRequest => (new PendingActionResource($result))->response()->setStatusCode(202),
                default => response()->noContent(),
            };
        };

        // Preserve unkeyed DELETE for existing clients. A keyed proposal's
        // receipt and approval commit in the same transaction.
        $response = $request->hasHeader('Idempotency-Key')
            ? $this->replay->prepareTrashTransition($request, $operation, ['on_behalf_of' => $this->onBehalfOf->currentPrincipalId()])
            : $operation();
        if ($response instanceof AuthorizationDenied) {
            throw $response;
        }

        assert($response !== null);
        if ($area === TrashArea::Documents && $response instanceof JsonResponse) {
            // A previous receipt is no authority to read a private subtree
            // after its sharing settings change.
            $this->visibility->approvals($actor, $workspace)->findOrFail($response->getData(true)['approval']['id']);
        }

        return $response;
    }
}
