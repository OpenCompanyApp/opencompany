<?php

namespace App\Http\Controllers\Api\V1\Work;

use App\Domain\Work\Application\TokenAnalytics;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Work\WorkReportRequest;
use App\Http\Resources\V1\Work\TokenUsageResource;
use App\Http\Resources\V1\Work\WorkspaceStatusResource;
use App\Services\WorkspaceStatusService;

/** Read-only workspace aggregates for monitoring work and usage. */
class WorkReportController
{
    public function status(EmptyRequest $request, WorkspaceStatusService $status): WorkspaceStatusResource
    {
        $payload = $status->gather(workspace()->id);
        unset($payload['conversation']);

        return new WorkspaceStatusResource($payload);
    }

    public function usage(WorkReportRequest $request, TokenAnalytics $analytics): TokenUsageResource
    {
        return new TokenUsageResource($analytics->summarize(workspace()->id, (string) $request->validated('period', '30')));
    }
}
