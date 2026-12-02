<?php

namespace App\Http\Controllers\Api\V1\WorkspaceAdmin;

use App\Domain\Authorization\Application\AuthorizationLedger;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\WorkspaceAdmin\LedgerRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\WorkspaceAdmin\LedgerEntryResource;
use App\Http\Resources\V1\WorkspaceAdmin\LedgerVerificationResource;

/** Reads the workspace's append-only authorization ledger through audit.read. */
class LedgerController
{
    public function __construct(
        private readonly AuthorizationLedger $ledger,
        private readonly AuthorizationService $authorization,
    ) {}

    public function index(LedgerRequest $request): CursorResourceCollection
    {
        $this->authorization->authorize($request->actor(), 'audit.read', workspace());
        $cursor = $request->cursor(['sequence' => fn ($sequence) => is_int($sequence) && $sequence > 0]);
        $page = $this->ledger->query(workspace(), $request->validated())->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, LedgerEntryResource::class);
    }

    public function verify(EmptyRequest $request): LedgerVerificationResource
    {
        $this->authorization->authorize($request->actor(), 'audit.read', workspace());

        return new LedgerVerificationResource($this->ledger->verify((string) workspace()->id));
    }
}
