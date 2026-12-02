<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Work\Application\Lists\ManageLists;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\TablesLists\ItemRequest;
use App\Http\Requests\V1\TablesLists\TemplateListRequest;
use App\Http\Requests\V1\TablesLists\TemplateRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\TablesLists\ItemResource;
use App\Http\Resources\V1\TablesLists\TemplateResource;
use App\Models\ListTemplate;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;

/** Manages reusable item defaults and creation from an authorized template. */
final class ListTemplateController extends AreaController
{
    public function index(TemplateListRequest $request): CursorResourceCollection
    {
        $this->authorizeRead($request);
        $templates = ListTemplate::forWorkspace();
        if ($request->validated('state', 'active') === 'active') {
            $templates->where('is_active', true);
        }

        return $this->page($request, $templates, TemplateResource::class, ['name' => 'asc', 'id' => 'asc']);
    }

    public function show(EmptyRequest $request, string $workspace, string $template): TemplateResource
    {
        $this->authorizeRead($request);

        return new TemplateResource(ListTemplate::forWorkspace()->findOrFail($template));
    }

    public function store(TemplateRequest $request, ManageLists $lists): JsonResponse
    {
        $fields = $request->validated();
        $lists->checkReferences(workspace(), $fields, $request->actor());

        return app(IdempotentReplay::class)->run($request, function () use ($request, $lists, $fields): JsonResponse {
            $template = $lists->createTemplate(workspace(), $fields, $request->actor());

            return $this->created(new TemplateResource($template->refresh()));
        });
    }

    public function update(TemplateRequest $request, string $workspace, string $template, ManageLists $lists): TemplateResource
    {
        $record = ListTemplate::forWorkspace()->findOrFail($template);
        $fields = $request->validated();
        $lists->checkReferences(workspace(), $fields, $request->actor());
        $record->update($fields);

        return new TemplateResource($record);
    }

    public function destroy(EmptyRequest $request, string $workspace, string $template): Response
    {
        ListTemplate::forWorkspace()->findOrFail($template)->delete();

        return response()->noContent();
    }

    public function instantiate(ItemRequest $request, string $workspace, string $template, ManageLists $lists): JsonResponse
    {
        $record = ListTemplate::forWorkspace()->findOrFail($template);
        $lists->assertTemplateItemReferences(workspace(), $record, $request->validated(), $request->actor());

        return app(IdempotentReplay::class)->run($request, function () use ($request, $record, $lists): JsonResponse {
            $item = $lists->instantiate(workspace(), $record, $request->validated(), $request->actor());

            return $this->created(new ItemResource($item->load('collaboratorPivots')));
        });
    }
}
