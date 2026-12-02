<?php

namespace App\Http\Controllers\Api;

use App\Domain\Accounts\Application\AccountSessions;
use App\Domain\Collaboration\Application\WorkspaceInvitations;
use App\Http\Controllers\Controller;
use App\Models\WorkspaceInvitation;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\Rules;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;

/** Legacy response and session adapter for the common invitation claim. */
class InvitationController extends Controller
{
    /** Accept an invitation as a signed-in human or create their invited account. */
    public function accept(
        Request $request, string $token, WorkspaceInvitations $invitations, AccountSessions $sessions,
    ): JsonResponse {
        $existing = WorkspaceInvitation::query()->where('token', $token)->firstOrFail();
        if (! $existing->isPending()) {
            return $this->alreadyAccepted();
        }

        $actor = $request->user();
        $registration = $actor !== null ? [] : $request->validate([
            'name' => 'required|string|max:255',
            'password' => ['required', 'confirmed', Rules\Password::defaults()],
        ]);

        try {
            [$user, $invitation] = $invitations->accept($token, $actor, $registration);
        } catch (ConflictHttpException) {
            return response()->json(['message' => 'An account with this email already exists. Please log in first.'], 422);
        } catch (ModelNotFoundException $failure) {
            if ($existing->fresh()?->accepted_at !== null) {
                return $this->alreadyAccepted();
            }

            throw $failure;
        }

        if ($actor === null) {
            $sessions->start($request, $user);
        }

        session(['current_workspace_id' => $invitation->workspace_id]);

        return response()->json(['workspace' => $invitation->workspace]);
    }

    private function alreadyAccepted(): JsonResponse
    {
        return response()->json(['message' => 'Invitation has already been accepted.'], 422);
    }
}
