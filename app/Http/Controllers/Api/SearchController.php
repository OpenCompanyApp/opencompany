<?php

namespace App\Http\Controllers\Api;

use App\Domain\Accounts\Application\WorkspaceSearch;
use App\Http\Controllers\Controller;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Legacy grouped search response, backed by the same visibility rules as v1. */
class SearchController extends Controller
{
    public function index(Request $request, WorkspaceSearch $search): JsonResponse
    {
        $query = $request->input('q');

        return response()->json($search->legacyResults(
            $request->user(), workspace(), empty($query) ? '' : (string) $query, $request->input('type'),
        ));
    }
}
