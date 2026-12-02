<?php

namespace App\Http\Resources\V1\Account;

use App\Http\Resources\V1\V1Resource;
use App\Models\Channel;
use App\Models\Document;
use App\Models\Message;
use App\Models\Task;
use App\Models\User;
use Illuminate\Http\Request;
use Illuminate\Support\Str;

/** Projects authorized search results to display fields and IDs for client navigation. */
class SearchResultResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $match = $this->resource;
        [$type, $title, $detail] = match (true) {
            $match instanceof User => ['user', $match->name, null],
            $match instanceof Channel => ['channel', $match->name, $match->description],
            $match instanceof Message => ['message', null, $match->content],
            $match instanceof Task => ['task', $match->title, $match->description],
            $match instanceof Document => ['document', $match->title, null],
            default => throw new \LogicException('Unrecognized workspace search result.'),
        };

        return [
            'id' => (string) $match->id,
            'type' => $type,
            'title' => $title,
            'excerpt' => $detail === null ? null : Str::limit(strip_tags($detail), 240),
            'channel_id' => $match instanceof Message ? (string) $match->channel_id : null,
            'user_type' => $match instanceof User ? $match->type : null,
        ];
    }
}
