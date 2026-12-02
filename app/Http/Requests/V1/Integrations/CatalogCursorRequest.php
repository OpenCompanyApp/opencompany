<?php

namespace App\Http\Requests\V1\Integrations;

use App\Http\Requests\V1\CursorRequest;
use Illuminate\Pagination\Cursor;
use Illuminate\Pagination\CursorPaginator;

/** Cursor pagination for finite in-memory catalogs keyed by opaque string ID. */
class CatalogCursorRequest extends CursorRequest
{
    /**
     * @template TItem of array{id: string}
     *
     * @param iterable<TItem> $items
     * @return CursorPaginator<int, TItem>
     */
    public function page(iterable $items): CursorPaginator
    {
        $items = collect($items)->keyBy('id')->sortKeys(SORT_STRING);
        $encoded = $this->cursor(['id' => static fn (mixed $id): bool => is_string($id) && $items->has($id)]);
        $cursor = Cursor::fromEncoded($encoded);

        if ($cursor !== null) {
            $boundary = $cursor->parameter('id');
            $items = $cursor->pointsToNextItems()
                ? $items->filter(fn (array $row): bool => strcmp($row['id'], $boundary) > 0)
                : $items->filter(fn (array $row): bool => strcmp($row['id'], $boundary) < 0)->reverse();
        }

        return new CursorPaginator(
            $items->take($this->limit() + 1)->values(),
            $this->limit(),
            $cursor,
            ['parameters' => ['id']],
        );
    }
}
