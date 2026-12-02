<?php

namespace App\Domain\Calendar\Application;

use App\Models\CalendarFeed;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Str;

/** Manages personal subscription credentials scoped to an owner and workspace. */
class ManageCalendarFeeds
{
    /**
     * Each feed is a credential, so a workspace administrator sees only their own.
     *
     * @return Builder<CalendarFeed>
     */
    public function query(Workspace $workspace, User $owner): Builder
    {
        return CalendarFeed::forWorkspace($workspace)->where('user_id', $owner->id);
    }

    public function find(Workspace $workspace, User $owner, string $id): CalendarFeed
    {
        abort_unless(Str::isUuid($id), 404);

        return $this->query($workspace, $owner)->findOrFail($id);
    }

    public function create(Workspace $workspace, User $owner, ?string $name): CalendarFeed
    {
        return CalendarFeed::create([
            'workspace_id' => $workspace->id,
            'user_id' => $owner->id,
            'name' => $name ?? 'My Calendar',
        ]);
    }

    public function url(CalendarFeed $feed): string
    {
        return url("/cal/{$feed->token}.ics");
    }
}
