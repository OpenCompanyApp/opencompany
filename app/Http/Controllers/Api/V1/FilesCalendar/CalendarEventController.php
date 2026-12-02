<?php

namespace App\Http\Controllers\Api\V1\FilesCalendar;

use App\Domain\Calendar\Application\ManageCalendarEvents;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\FilesCalendar\CalendarEventRequest;
use App\Http\Requests\V1\FilesCalendar\ListCalendarEventsRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\FilesCalendar\CalendarEventResource;
use App\Models\CalendarEvent;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Pagination\Cursor;
use Illuminate\Pagination\CursorPaginator;
use Illuminate\Support\Str;

/** Calendar records and range-based occurrence reads for the path workspace. */
class CalendarEventController
{
    public function __construct(private ManageCalendarEvents $calendar) {}

    public function index(ListCalendarEventsRequest $request): CursorResourceCollection
    {
        [$start, $end] = $request->window();
        $participant = $request->validated('participant_id');
        if ($participant !== null) {
            $this->calendar->assertParticipant(workspace(), $participant);
        }
        $idKey = ['id' => fn ($id) => is_string($id) && Str::isUuid($id)];

        if ($start === null) {
            $page = $this->calendar->baseQuery(workspace(), $participant)
                ->orderBy('id')->cursorPaginate($request->limit(), cursor: $request->cursor($idKey));
        } else {
            // Occurrences exist only in the calendar service, so paginate the
            // bounded expansion with a start instant and series ID tie breaker.
            $encoded = $request->cursor($idKey + ['start_at' => fn ($value) => is_string($value)
                && preg_match('/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/D', $value) === 1]);
            $cursor = Cursor::fromEncoded($encoded);
            // Use the effective start rather than the stored series start.
            $key = static fn (CalendarEvent $event) => [$event->start_at->format('Y-m-d H:i:s'), $event->id];
            $previous = $cursor?->pointsToPreviousItems() ?? false;
            $events = $this->calendar->list(workspace(), $start, $end, $participant)->sortBy($key);
            if ($cursor !== null) {
                $boundary = [$cursor->parameter('start_at'), $cursor->parameter('id')];
                $events = $events->filter(fn (CalendarEvent $event) => $previous
                    ? $key($event) < $boundary : $key($event) > $boundary);
            }
            $window = ($previous ? $events->reverse() : $events)->take($request->limit() + 1);
            $page = new CursorPaginator($window->values(), $request->limit(), $cursor, [
                'parameters' => ['start_at', 'id'],
            ]);
        }

        return new CursorResourceCollection($page, CalendarEventResource::class);
    }

    public function show(EmptyRequest $request, string $workspace, string $event): CalendarEventResource
    {
        return new CalendarEventResource($this->calendar->show(workspace(), $event));
    }

    public function store(CalendarEventRequest $request): JsonResponse
    {
        $input = $this->input($request);

        return app(IdempotentReplay::class)->run($request, function () use ($request, $input): JsonResponse {
            $event = $this->calendar->create(workspace(), $request->actor(), $input);

            return (new CalendarEventResource($event))->response()->setStatusCode(201);
        });
    }

    public function update(CalendarEventRequest $request, string $workspace, string $event): CalendarEventResource
    {
        return new CalendarEventResource($this->calendar->updateValidated(workspace(), $event, $this->input($request)));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $event): Response
    {
        $this->calendar->show(workspace(), $event)->delete();

        return response()->noContent();
    }

    /** @return array<string, mixed> */
    private function input(CalendarEventRequest $request): array
    {
        $input = $request->calendarFields();
        foreach ($input['attendeeIds'] ?? [] as $id) {
            $this->calendar->assertParticipant(workspace(), $id);
        }

        return $input;
    }
}
