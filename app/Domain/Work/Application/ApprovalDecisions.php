<?php

namespace App\Domain\Work\Application;

use App\Domain\Authorization\Application\ApprovalResolutionDenied;
use App\Domain\Authorization\Application\ApprovalResolutionPolicy;
use App\Domain\Authorization\Application\ManagePolicyGrants;
use App\Domain\Authorization\Policy\PresetGates;
use App\Models\AgentRunRecord;
use App\Models\ApprovalRequest;
use App\Models\User;
use App\Models\Workspace;
use DateTimeImmutable;
use Illuminate\Support\Facades\DB;
use Illuminate\Validation\ValidationException;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/**
 * Owns the locked Work decision and exception grant. Transports use this same
 * transition before replaying a tool or finishing a durable file purge claim.
 */
final class ApprovalDecisions
{
    public function __construct(
        private ApprovalResolutionPolicy $policy,
        private WorkVisibility $visibility,
        private ManagePolicyGrants $grants,
    ) {}

    /**
     * Re-read the approval and authorize under the workspace lock before
     * running a domain transition. A v1 caller supplies its authorized tenant
     * so concealed approvals stay 404, even if access changes during the wait.
     *
     * @template TResult
     *
     * @param  callable(Workspace, ApprovalRequest, User): TResult  $transition
     * @return TResult
     */
    public function underLock(ApprovalRequest $approval, ?User $responder, ?Workspace $visibleIn, callable $transition): mixed
    {
        if ($approval->workspace_id === null) {
            // Historical approvals without a tenant cannot enter a transition.
            $this->policy->authorize($approval, $responder);
            throw new \LogicException('An approval decision requires a workspace.');
        }

        $result = DB::transaction(function () use ($approval, $responder, $visibleIn, $transition) {
            $workspace = Workspace::lockForTransition($visibleIn->id ?? $approval->workspace_id);
            $query = $visibleIn !== null && $responder !== null
                ? $this->visibility->approvals($responder, $workspace)
                : ApprovalRequest::forWorkspace($workspace);
            $locked = $query->lockForUpdate()->findOrFail($approval->id);

            // PHP v1 authenticates human sessions only. If that entry point
            // gains scoped bearer credentials, check them here after visibility
            // and before the ledger-backed responder policy.
            try {
                $this->policy->authorize($locked, $responder);
            } catch (ApprovalResolutionDenied $denied) {
                // Commit the ledger even when the policy refuses the responder.
                return $denied;
            }

            assert($responder !== null); // The policy rejects unattributed decisions.

            return $transition($workspace, $locked, $responder);
        });

        if ($result instanceof ApprovalResolutionDenied || $result instanceof ValidationException || $result instanceof ConflictHttpException) {
            throw $result;
        }

        return $result;
    }

    /**
     * Validate the persisted binding before claiming a normal approval.
     * Return expected validation failures to commit the authorization ledger.
     * The claim, grant and grant audit must succeed in the same transaction.
     */
    public function claim(
        Workspace $workspace,
        ApprovalRequest $approval,
        string $status,
        User $responder,
        string $scope,
        ?DateTimeImmutable $expiresAt,
    ): bool|ValidationException|ConflictHttpException {
        if ($approval->effectiveStatus() === 'expired') {
            return new ConflictHttpException('This approval has expired.');
        }
        if ($approval->status !== 'pending') {
            return false;
        }

        $data = null;
        if ($status === 'approved' && $scope !== 'once') {
            $data = $this->exception($workspace, $approval, $scope, $expiresAt);
            if ($data instanceof ValidationException) {
                return $data;
            }
            $approval->tool_execution_context = [
                ...($approval->tool_execution_context ?? []),
                'decision_scope' => $scope,
            ];
        }

        // Use the conditional claim as the arbiter even on drivers without
        // row locks. Bypass model update observers as the executor publishes
        // the committed result and owns the existing replay lifecycle.
        $changes = [
            'status' => $status,
            'responded_by_id' => $responder->id,
            'responded_at' => now(),
        ];
        if ($data !== null) {
            $changes['tool_execution_context'] = $approval->getAttributes()['tool_execution_context'];
        }
        $claimed = ApprovalRequest::forWorkspace($workspace)->whereKey($approval->id)
            ->where('status', 'pending')->update($changes);

        if ($claimed === 1 && $data !== null) {
            $this->grants->issue($responder, $workspace, $data['agent'], $data['grant'], $data['exact_call'], $approval->id);
        }

        return $claimed === 1;
    }

    /** Reject a non-once choice when the stored approval has no eligible call. */
    public function invalidScope(): ValidationException
    {
        return ValidationException::withMessages(['scope' => 'This approval cannot create that exception.']);
    }

    /**
     * Read the native server-side pin and verify its run before looking at
     * expiry. Description fields and legacy tool names convey no authority.
     *
     * @return array{agent: User, grant: array<string, mixed>, exact_call: string}|ValidationException
     */
    private function exception(Workspace $workspace, ApprovalRequest $approval, string $scope, ?DateTimeImmutable $expiresAt): array|ValidationException
    {
        $pin = $approval->tool_execution_context['pin'] ?? null;
        $tool = is_array($pin) ? ($pin['tool'] ?? null) : null;
        $digest = is_array($pin) ? ($pin['digest'] ?? null) : null;
        $class = is_array($pin) ? ($pin['action_class'] ?? null) : null;
        if (! is_string($tool) || preg_match('/\A[a-zA-Z0-9_-]{1,64}\z/', $tool) !== 1
            || ! is_string($digest) || preg_match('/\A[0-9a-f]{64}\z/', $digest) !== 1
            || ! is_string($class) || ! PresetGates::permitsScopedException($class)
            || ($scope === 'always' && in_array($class, PresetGates::NO_ALWAYS_EXCEPTION, true))) {
            return $this->invalidScope();
        }

        $runId = $approval->runtimeRunId();
        $run = $runId === null ? null : AgentRunRecord::forWorkspace($workspace)
            ->where('agent_id', $approval->requester_id)->where('channel_id', $approval->channel_id)
            ->lockForUpdate()->find($runId);
        $agent = $run === null ? null : User::query()->where('workspace_id', $workspace->id)
            ->where('type', 'agent')->find($approval->requester_id);
        if ($run === null || $agent === null) {
            return $this->invalidScope();
        }
        if ($scope === 'until' && ($expiresAt === null || $expiresAt->getTimestamp() <= now()->getTimestamp())) {
            return ValidationException::withMessages(['expires_at' => 'Choose a future expiry.']);
        }

        return [
            'agent' => $agent,
            'exact_call' => $digest,
            'grant' => [
                'tool_slug' => $tool,
                'scope' => $scope,
                'run_id' => $run->id,
                'task_id' => $run->task_id,
                'expires_at' => $expiresAt,
                'reason' => 'Approval '.$approval->id,
            ],
        ];
    }
}
