<?php

namespace App\Http\Controllers\Api;

use App\Domain\Governance\RunReverter;
use App\Http\Controllers\Controller;
use App\Domain\Work\Application\WorkVisibility;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/**
 * "Revert this run" API (governance-model.md "Change sets").
 *
 * Owns: resolving the run inside the active workspace and handing it to
 * RunReverter, attributed to the requesting human. A human caller may revert only visible work. The reverter preserves
 * later edits.
 */
class AgentRunRevertController extends Controller
{
    public function __invoke(Request $request, string $runId, RunReverter $reverter, WorkVisibility $work): JsonResponse
    {
        $user = $request->user();
        abort_if($user === null || $user->type === 'agent', 403);

        $run = $work->runs($user, workspace())
            ->findOrFail($runId);

        return response()->json($reverter->revert($run, $user));
    }
}
