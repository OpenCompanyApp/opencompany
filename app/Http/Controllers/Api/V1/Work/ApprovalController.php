<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Domain\Authorization\Application\ApprovalResolutionDenied;
use App\Domain\Work\Application\ManageApprovals;
use App\Http\Api\V1\ApiProblem;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Work\ApprovalCreateRequest;
use App\Http\Requests\V1\Work\ApprovalDecisionRequest;
use App\Http\Requests\V1\Work\ApprovalListRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Work\ApprovalCountsResource;
use App\Http\Resources\V1\Work\ApprovalResource;
use App\Services\ApprovalExecutionService;
use Illuminate\Http\JsonResponse;

/** Workspace approval inbox; resolution policy is enforced by the shared executor. */
class ApprovalController
{
    public function __construct(private ManageApprovals $approvals) {}

    public function index(ApprovalListRequest $request): CursorResourceCollection
    {
        return new CursorResourceCollection(
            $this->approvals->query(
                $request->actor(),
                $request->validated('status'), $request->validated('search'), $request->validated('type'),
            )
                ->whereNotNull('created_at')->orderByDesc('created_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), cursor: $request->position()),
            ApprovalResource::class,
        );
    }

    public function counts(EmptyRequest $request): ApprovalCountsResource
    {
        return new ApprovalCountsResource($this->approvals->counts($request->actor()));
    }

    public function show(EmptyRequest $request, string $workspace, string $approval): ApprovalResource
    {
        return new ApprovalResource($this->approvals->query($request->actor())->findOrFail($approval));
    }

    public function store(ApprovalCreateRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $actor = $request->actor();
        $data = $request->validated();
        $this->approvals->resolveCreateReferences($actor, $data);

        return $replay->run($request, fn () => (new ApprovalResource($this->approvals->create($actor, $data)))
            ->response()->setStatusCode(201));
    }

    public function decide(
        ApprovalDecisionRequest $request,
        string $workspace,
        string $approval,
        ApprovalExecutionService $executor,
    ): ApprovalResource {
        $actor = $request->actor();
        // Synchronous approval replay can reset the workspace binding.
        $tenant = workspace();
        $record = $this->approvals->query($actor, tenant: $tenant)->findOrFail($approval);

        try {
            $resolved = $executor->resolve(
                $record,
                $request->validated('decision'),
                $actor,
                $request->validated('scope', 'once'),
                $request->expiry(),
                $tenant,
            );
        } catch (ApprovalResolutionDenied $denied) {
            throw new ApiProblem(403, $denied->reason, $denied->getMessage());
        }

        if (! $resolved) {
            throw new ApiProblem(409, 'conflict', 'This approval has already been resolved.');
        }

        return new ApprovalResource($this->approvals->query($actor, tenant: $tenant)->findOrFail($record->id));
    }
}
