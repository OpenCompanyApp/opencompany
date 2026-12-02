<?php

namespace App\Http\Controllers\Api;

use App\Domain\Developer\Application\RunCodeConsole;
use App\Http\Controllers\Controller;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/**
 * Developer console endpoint for capability-empty mruby execution.
 *
 * This intentionally runs without an app bridge, so console snippets can test
 * Ruby syntax/helpers without gaining agent tools or workspace data.
 */
final class CodeConsoleController extends Controller
{
    public function __construct(
        private RunCodeConsole $console,
    ) {}

    public function execute(Request $request): JsonResponse
    {
        $request->validate([
            'code' => 'required|string|max:524288',
            'mode' => 'nullable|string|in:validate,execute',
        ]);

        $result = $this->console->run(
            $request->string('code')->toString(),
            $request->input('mode') === 'validate',
        );

        return response()->json($result->toArray());
    }
}
