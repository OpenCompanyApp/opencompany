<?php

namespace App\Http\Controllers\Api;

use App\Domain\Developer\Application\ReadToolCatalog;
use App\Http\Controllers\Controller;
use Illuminate\Http\JsonResponse;

/** Legacy developer documentation shape, backed by the shared catalog service. */
final class ToolCatalogController extends Controller
{
    public function index(ReadToolCatalog $catalog): JsonResponse
    {
        return response()->json($catalog->read());
    }
}
