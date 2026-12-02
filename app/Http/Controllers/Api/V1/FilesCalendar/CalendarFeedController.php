<?php

namespace App\Http\Controllers\Api\V1\FilesCalendar;

use App\Http\Api\V1\IdempotentReplay;
use App\Domain\Calendar\Application\ManageCalendarFeeds;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\FilesCalendar\CalendarFeedRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\FilesCalendar\CalendarFeedResource;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;

/** Lists, issues and revokes a member's calendar subscription credentials. */
class CalendarFeedController
{
    public function __construct(private ManageCalendarFeeds $feeds) {}

    public function index(CursorRequest $request): JsonResponse
    {
        $cursor = $request->cursor(['id' => fn ($id) => is_string($id) && Str::isUuid($id)]);
        $page = $this->feeds->query(workspace(), $request->actor())->orderByDesc('id')
            ->cursorPaginate($request->limit(), cursor: $cursor);

        return (new CursorResourceCollection($page, CalendarFeedResource::class))->response()->header('Cache-Control', 'no-store');
    }

    public function show(EmptyRequest $request, string $workspace, string $feed): JsonResponse
    {
        return (new CalendarFeedResource($this->feeds->find(workspace(), $request->actor(), $feed)))
            ->response()->header('Cache-Control', 'no-store');
    }

    public function store(CalendarFeedRequest $request): JsonResponse
    {
        return app(IdempotentReplay::class)->run($request, function () use ($request): JsonResponse {
            $feed = $this->feeds->create(workspace(), $request->actor(), $request->validated('name'));

            return (new CalendarFeedResource($feed))->response()->setStatusCode(201)->header('Cache-Control', 'no-store');
        }, encryptBody: true);
    }

    public function update(CalendarFeedRequest $request, string $workspace, string $feed): JsonResponse
    {
        $model = $this->feeds->find(workspace(), $request->actor(), $feed);
        $model->update($request->validated());

        return (new CalendarFeedResource($model))->response()->header('Cache-Control', 'no-store');
    }

    public function destroy(EmptyRequest $request, string $workspace, string $feed): Response
    {
        $this->feeds->find(workspace(), $request->actor(), $feed)->delete();

        return response()->noContent();
    }
}
