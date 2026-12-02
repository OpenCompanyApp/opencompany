<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\V1Resource;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Str;

/**
 * HTTP helpers for tables and lists. The router has already resolved the
 * caller's workspace membership and applied the workspace write guard.
 */
abstract class AreaController
{
    protected function authorizeRead(V1Request $request): void
    {
        app(AuthorizationService::class)->authorize($request->actor(), 'workspace.read', workspace());
    }

    /**
     * Validate the ordering keys against the query before Laravel constructs its keyset predicate.
     *
     * @param Builder<*> $query
     * @param  class-string<V1Resource>  $resource
     * @param  array<string, 'asc'|'desc'>  $order
     */
    protected function page(CursorRequest $request, Builder $query, string $resource, array $order, bool $uuid = false): CursorResourceCollection
    {
        $keys = [];
        foreach ($order as $column => $direction) {
            $query->orderBy($column, $direction);
            $keys[$column] = match ($column) {
                'id' => fn (mixed $value): bool => is_string($value) && CursorRequest::validId($value) && (! $uuid || Str::isUuid($value)),
                'position', 'order' => is_int(...),
                'created_at' => CursorRequest::validTimestamp(...),
                default => fn (mixed $value): bool => is_string($value) && strlen($value) <= 255,
            };
        }

        return new CursorResourceCollection(
            $query->cursorPaginate($request->limit(), ['*'], 'cursor', $request->cursor($keys)),
            $resource,
        );
    }

    protected function created(V1Resource $resource): JsonResponse
    {
        return $resource->response()->setStatusCode(201);
    }
}
