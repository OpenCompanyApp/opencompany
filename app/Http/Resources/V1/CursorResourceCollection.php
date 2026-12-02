<?php

namespace App\Http\Resources\V1;

use Illuminate\Http\Request;
use Illuminate\Http\Resources\Json\JsonResource;
use Illuminate\Pagination\CursorPaginator;

/** Emits only the v1 cursor envelope, bypassing Laravel's default links and meta. */
class CursorResourceCollection extends V1Resource
{
    /**
     * @param  CursorPaginator<int, mixed>  $paginator
     * @param  class-string<JsonResource>  $itemResource
     */
    public function __construct(CursorPaginator $paginator, private readonly string $itemResource)
    {
        parent::__construct($paginator);
    }

    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var CursorPaginator<int, mixed> $page */
        $page = $this->resource;
        $next = $page->nextCursor();

        return [
            'data' => $this->itemResource::collection($page->getCollection()),
            'meta' => [
                'next_cursor' => $next?->encode(),
                'prev_cursor' => $page->previousCursor()?->encode(),
                'has_more' => $next !== null,
            ],
        ];
    }
}
