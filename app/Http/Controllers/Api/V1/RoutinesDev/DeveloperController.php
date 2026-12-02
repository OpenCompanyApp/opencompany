<?php

namespace App\Http\Controllers\Api\V1\RoutinesDev;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Developer\Application\ReadToolCatalog;
use App\Domain\Developer\Application\RunCodeConsole;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\RoutinesDev\CodeExecutionRequest;
use App\Http\Resources\V1\RoutinesDev\CodeExecutionResource;
use App\Http\Resources\V1\RoutinesDev\ToolCatalogResource;

/** Documentation and isolated console execution for a member workspace. */
final class DeveloperController
{
    public function catalog(
        EmptyRequest $request,
        AuthorizationService $authorization,
        ReadToolCatalog $catalog,
    ): ToolCatalogResource {
        $authorization->authorize($request->actor(), 'workspace.read', workspace());

        return new ToolCatalogResource($catalog->read());
    }

    public function execute(CodeExecutionRequest $request, RunCodeConsole $console): CodeExecutionResource
    {
        return new CodeExecutionResource($console->run(
            $request->validated('code'),
            $request->validated('mode') === 'validate',
        ));
    }
}
