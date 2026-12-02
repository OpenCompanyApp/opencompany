<?php

namespace App\Http\Controllers\Api;

use App\Domain\Calendar\Application\ManageCalendarEvents;
use App\Domain\Calendar\Application\ManageCalendarFeeds;
use App\Http\Controllers\Controller;
use App\Models\CalendarFeed;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Http\Response;
use Illuminate\Support\Collection;

class CalendarFeedController extends Controller
{
    /**
     * @return Collection<int, mixed>
     */
    public function index(ManageCalendarFeeds $feeds): Collection
    {
        return $feeds->query(workspace(), auth()->user())
            ->orderBy('created_at', 'desc')
            ->get()
            ->map(function (CalendarFeed $feed) use ($feeds) {
                return [
                    'id' => $feed->id,
                    'name' => $feed->name,
                    'token' => $feed->token,
                    'url' => $feeds->url($feed),
                    'createdAt' => $feed->created_at,
                ];
            });
    }

    public function store(Request $request, ManageCalendarFeeds $feeds): JsonResponse
    {
        $request->validate([
            'name' => 'nullable|string|max:255',
        ]);

        $feed = $feeds->create(workspace(), $request->user(), $request->input('name'));

        return response()->json([
            'id' => $feed->id,
            'name' => $feed->name,
            'token' => $feed->token,
            'url' => $feeds->url($feed),
            'createdAt' => $feed->created_at,
        ], 201);
    }

    public function destroy(string $id, ManageCalendarFeeds $feeds): JsonResponse
    {
        $feed = $feeds->find(workspace(), auth()->user(), $id);
        $feed->delete();

        return response()->json(['success' => true]);
    }

    /**
     * Public ICS feed endpoint — no auth required, uses token.
     */
    public function feed(string $token, ManageCalendarEvents $calendar): Response
    {
        $feed = CalendarFeed::where('token', $token)->firstOrFail();
        $content = $calendar->exportIcs(
            $feed->workspace,
            now()->subDays(30),
            now()->addYear(),
            $feed->user_id,
            $feed->name ?? 'OpenCompany',
        );

        return response($content, 200, ['Content-Type' => 'text/calendar; charset=utf-8']);
    }
}
