<?php

namespace App\Http\Controllers\Api\V1\RoutinesDev;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Routines\Application\ManageRoutines;
use App\Domain\Trash\Application\DefinitionTrash;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Api\V1\PurgeResponse;
use App\Domain\Trash\Application\PurgeArea;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\RoutinesDev\BulkRoutineInput;
use App\Http\Requests\V1\RoutinesDev\RoutineInput;
use App\Http\Requests\V1\RoutinesDev\SchedulePreviewRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\RoutinesDev\RoutineBatchResource;
use App\Http\Resources\V1\RoutinesDev\RoutineResource;
use App\Http\Resources\V1\RoutinesDev\RoutineRunResource;
use App\Http\Resources\V1\RoutinesDev\SchedulePreviewResource;
use App\Http\Resources\V1\RoutinesDev\ScriptRevisionResource;
use App\Http\Resources\V1\Trash\TrashEntryResource;
use App\Models\Routine;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

/**
 * Versioned routine inventory and run history. The workspace middleware guards
 * writes. ManageRoutines owns definition changes, source admission and dispatch.
 */
final class RoutineController
{
    public function __construct(
        private ManageRoutines $routines,
        private AuthorizationService $authorization,
    ) {}

    public function index(CursorRequest $request): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $cursor = $request->cursor(['name' => is_string(...), 'id' => is_string(...)]);
        $page = $this->routines->routineQuery()->orderBy('name')->orderBy('id')
            ->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, RoutineResource::class);
    }

    public function show(EmptyRequest $request, string $workspace, string $routine): RoutineResource
    {
        $this->authorizeRead($request);

        return new RoutineResource($this->routines->show($routine));
    }

    /** Create only after resolving the assignment and validating the schedule. */
    public function store(RoutineInput $request): JsonResponse
    {
        $input = $request->definition();
        $this->routines->assignedAgent($input['agentId']);
        $this->routines->scheduledTimes($input['cronExpression'], $input['timezone'] ?? 'UTC');

        return app(IdempotentReplay::class)->run($request, function () use ($request, $input): JsonResponse {
            $routine = $this->routines->create([...$input, 'createdById' => $request->actor()->id]);

            return (new RoutineResource($routine))->response()->setStatusCode(201);
        });
    }

    /** Preserve omitted fields and check new references before editing the scoped routine. */
    public function update(RoutineInput $request, string $workspace, string $routine): RoutineResource
    {
        $current = $this->routines->show($routine);
        $input = $request->definition();
        if (isset($input['agentId'])) {
            $this->routines->assignedAgent($input['agentId']);
        }
        if (isset($input['cronExpression']) || isset($input['timezone'])) {
            $this->routines->scheduledTimes(
                $input['cronExpression'] ?? $current->cron_expression,
                $input['timezone'] ?? $current->timezone,
            );
        }

        return new RoutineResource($this->routines->update($routine, $input));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $routine, DefinitionTrash $trash): Response
    {
        $trash->mutate($request->actor(), workspace(), Routine::class, $routine, 'delete');

        return response()->noContent();
    }

    public function trash(CursorRequest $request, DefinitionTrash $trash): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && $id !== '' && strlen($id) <= 255]);
        $page = $trash->query(workspace(), Routine::class)->orderBy('id')
            ->with(TrashEntryResource::approvalRelation(workspace()))
            ->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, TrashEntryResource::class);
    }

    public function restore(EmptyRequest $request, string $workspace, string $routine, DefinitionTrash $trash): Response
    {
        $trash->mutate($request->actor(), workspace(), Routine::class, $routine, 'restore');

        return response()->noContent();
    }

    public function purge(EmptyRequest $request, string $workspace, string $routine, PurgeResponse $purge): Response|JsonResponse
    {
        return $purge->run($request, PurgeArea::Routines, $routine);
    }

    public function bulkDelete(BulkRoutineInput $request): RoutineBatchResource
    {
        $ids = $request->validated('routine_ids');

        return new RoutineBatchResource($this->routines->bulkDelete($request->actor(), $ids, strict: true));
    }

    public function bulkRun(BulkRoutineInput $request): JsonResponse
    {
        $ids = $request->validated('routine_ids');
        $this->routines->assertSelectionExists($ids);

        return app(IdempotentReplay::class)->run($request, fn () => (new RoutineBatchResource($this->routines->bulkRun($ids)))->response()->setStatusCode(202));
    }

    public function run(EmptyRequest $request, string $workspace, string $routine): Response
    {
        $this->routines->show($routine);

        return app(IdempotentReplay::class)->run($request, function () use ($routine): Response {
            $this->routines->run($routine);

            return response()->noContent(202);
        });
    }

    public function runs(CursorRequest $request, string $workspace, string $routine): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $this->routines->show($routine);
        $cursor = $this->chronologicalCursor($request);
        $page = $this->routines->runQuery($routine)->whereNotNull('created_at')
            ->orderByDesc('created_at')->orderByDesc('id')
            ->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, RoutineRunResource::class);
    }

    public function revisions(CursorRequest $request, string $workspace, string $routine): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $parent = $this->routines->show($routine);
        $cursor = $this->chronologicalCursor($request);
        $page = $this->routines->revisionQuery($parent)->orderByDesc('created_at')->orderByDesc('id')
            ->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, ScriptRevisionResource::class);
    }

    public function revision(EmptyRequest $request, string $workspace, string $routine, string $revision): ScriptRevisionResource
    {
        $this->authorizeRead($request);
        $parent = $this->routines->show($routine);

        return new ScriptRevisionResource($this->routines->revision($parent, $revision));
    }

    public function previewSchedule(SchedulePreviewRequest $request): SchedulePreviewResource
    {
        $this->authorizeRead($request);

        return new SchedulePreviewResource($this->routines->scheduledTimes(
            $request->validated('cron_expression'),
            $request->validated('timezone', 'UTC'),
        ));
    }

    private function authorizeRead(V1Request $request): void
    {
        $this->authorization->authorize($request->actor(), 'workspace.read', workspace());
    }

    /** A chronological cursor must carry an SQL-safe timestamp and the UUID tie-breaker. */
    private function chronologicalCursor(CursorRequest $request): ?string
    {
        return $request->cursor([
            'id' => fn ($id) => is_string($id) && Str::isUuid($id),
            'created_at' => static function ($value): bool {
                if (! is_string($value) || ! preg_match('/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/D', $value)) {
                    return false;
                }

                $date = \DateTimeImmutable::createFromFormat('Y-m-d H:i:s', $value);

                return $date !== false && $date->format('Y-m-d H:i:s') === $value;
            },
        ]);
    }
}
