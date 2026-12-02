<?php

namespace App\Http\Controllers\Api;

use App\Domain\Work\Application\WorkspaceActivity;
use App\Http\Controllers\Controller;
use Carbon\Carbon;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Offset-based adapter for existing activity consumers during the SPA port. */
class ActivityController extends Controller
{
    public function index(Request $request, WorkspaceActivity $activity): JsonResponse
    {
        $limit = max(1, min((int) $request->input('limit', 50), 200));
        $offset = max(0, (int) $request->input('offset', 0));
        $type = $request->input('type');
        $query = $activity->query($request->user(), [
            'actor_id' => $request->input('userId'),
            'since' => $request->input('since') ? Carbon::parse($request->input('since'))->startOfDay() : null,
            'type' => in_array($type, ['message', 'task_started', 'task_completed', 'task_failed', 'approval_needed', 'approval_granted', 'approval_rejected', 'agent_spawned'], true) ? $type : null,
        ]);
        $total = $query->count();
        $rows = $query->orderByDesc('occurred_at')->orderByDesc('id')->offset($offset)->limit($limit)->get();
        $activity->addActors($rows);

        return response()->json([
            'data' => $rows->map(fn ($row) => [
                'id' => match ($row->type) {
                    'message' => 'msg-'.substr($row->id, strlen('message:')),
                    'approval_needed' => 'approval-req-'.$row->subject_id,
                    'approval_granted', 'approval_rejected' => 'approval-res-'.$row->subject_id,
                    'agent_spawned' => 'agent-'.$row->subject_id,
                    default => 'task-'.$row->type.'-'.$row->subject_id,
                },
                'type' => $row->type,
                'description' => $row->description,
                'actor' => $row->actor,
                'actor_id' => $row->actor_id,
                'timestamp' => \Illuminate\Support\Carbon::parse($row->occurred_at),
                'metadata' => match ($row->subject_type) {
                    'task' => ['taskTitle' => $row->label, 'taskId' => $row->subject_id],
                    'channel' => ['channelName' => $row->label, 'channelId' => $row->subject_id],
                    'approval' => array_filter(['amount' => $row->amount]),
                    default => [],
                },
                'url' => '/'.match ($row->subject_type) {
                    'task' => 'tasks',
                    'channel' => 'chat',
                    'approval' => 'approvals',
                    'agent' => 'agent',
                    default => throw new \LogicException('Unknown workspace activity subject.'),
                }.'/'.$row->subject_id,
            ]),
            'total' => $total,
            'hasMore' => $offset + $limit < $total,
        ]);
    }
}
