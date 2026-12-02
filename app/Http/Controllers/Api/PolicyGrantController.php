<?php

namespace App\Http\Controllers\Api;

use App\Domain\Authorization\Application\ManagePolicyGrants;
use App\Http\Controllers\Controller;
use App\Models\PolicyGrant;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\Rule;

/**
 * Admin API for scoped policy grants (Product Direction pillar 5).
 *
 * Owns: listing, creating and revoking exact-match grants that let one agent
 * run one tool without approval in a given scope. Routes sit behind
 * `workspace.admin`; agents can never call this. There is no UI yet (Inertia
 * is frozen; the messenger client will surface grants on approval cards).
 *
 * Workspace boundary: the agent must belong to the active workspace, and
 * grants are always created in and read from that workspace.
 */
class PolicyGrantController extends Controller
{
    public function __construct(private readonly ManagePolicyGrants $grants) {}

    public function index(string $agentId): JsonResponse
    {
        $agent = $this->grants->agent(workspace(), $agentId);

        return response()->json($this->grants->query(workspace(), $agent)
            ->orderByDesc('created_at')
            ->get());
    }

    public function store(Request $request, string $agentId): JsonResponse
    {
        $agent = $this->grants->agent(workspace(), $agentId);
        $data = $request->validate([
            'toolSlug' => ['required', 'string', 'max:200'],
            'scope' => ['required', Rule::in(PolicyGrant::SCOPES)],
            'runId' => ['required_if:scope,run', 'nullable', 'uuid'],
            'taskId' => ['required_if:scope,task', 'nullable', 'uuid'],
            'expiresAt' => ['required_if:scope,until', 'nullable', 'date', 'after:now'],
            'reason' => ['nullable', 'string', 'max:500'],
        ]);

        $grantData = [
            'tool_slug' => $data['toolSlug'],
            'scope' => $data['scope'],
            'run_id' => $data['runId'] ?? null,
            'task_id' => $data['taskId'] ?? null,
            'expires_at' => $data['expiresAt'] ?? null,
            'reason' => $data['reason'] ?? null,
        ];
        $this->grants->authorizeIssuance($request->user(), workspace(), $agent, $grantData);
        $grant = $this->grants->issue($request->user(), workspace(), $agent, $grantData);

        return response()->json($grant, 201);
    }

    public function destroy(Request $request, string $agentId, string $grantId): JsonResponse
    {
        $agent = $this->grants->agent(workspace(), $agentId);
        $this->grants->revoke($request->user(), workspace(), $agent, $grantId);

        return response()->json(['revoked' => true]);
    }
}
