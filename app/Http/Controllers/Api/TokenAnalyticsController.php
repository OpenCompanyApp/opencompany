<?php

namespace App\Http\Controllers\Api;

use App\Domain\Work\Application\TokenAnalytics;
use App\Http\Controllers\Controller;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Legacy transport for the workspace usage report. */
class TokenAnalyticsController extends Controller
{
    public function index(Request $request, TokenAnalytics $analytics): JsonResponse
    {
        return response()->json($analytics->summarize($request->user(), workspace(), (string) $request->input('period', '30')));
    }
}
