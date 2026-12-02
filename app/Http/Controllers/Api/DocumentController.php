<?php

namespace App\Http\Controllers\Api;

use App\Domain\Docs\Application\Documents;
use App\Domain\Docs\Application\DocumentVersionMismatch;
use App\Http\Controllers\Controller;
use App\Http\Resources\DocumentResource;
use App\Models\Document;
use App\Models\User;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Illuminate\Validation\ValidationException;

/** Legacy document HTTP representation, backed by the same domain operations as v1. */
class DocumentController extends Controller
{
    public function __construct(private readonly Documents $documents) {}

    /** @return Collection<int, Document> */
    public function index(Request $request): Collection
    {
        return $this->documents->readable($request->user(), $this->documents->query()
            ->with(['author', 'parent', 'permissions.user'])
            ->orderByDesc('updated_at')->get());
    }

    /** @return Collection<int, Document> */
    public function search(Request $request): Collection
    {
        return $this->documents->search($request->user(), trim($request->input('q', '')))->load('author');
    }

    public function show(Request $request, string $id): DocumentResource
    {
        $document = $this->documents->authorized($request->user(), $id)
            ->load(['author', 'parent', 'children', 'permissions.user', 'comments.author']);
        $document->setRelation('children', $this->documents->readable($request->user(), $document->children));

        return new DocumentResource($document);
    }

    public function store(Request $request): DocumentResource|JsonResponse
    {
        try {
            $document = $this->documents->create($request->user(), $request->only(['title', 'content', 'color', 'icon']) + [
                'parent_id' => $request->filled('parentId') ? $request->input('parentId') : null,
                'is_folder' => $request->input('isFolder', false),
                'viewer_ids' => (array) $request->input('viewerIds', []),
                'editor_ids' => (array) $request->input('editorIds', []),
            ]);
        } catch (ModelNotFoundException $failure) {
            if ($failure->getModel() !== User::class) {
                throw $failure;
            }

            return response()->json([
                'message' => 'Documents can only be shared with people and agents of this workspace.',
                'error' => 'target_not_in_workspace',
            ], 422);
        }

        return new DocumentResource($document->load(['author', 'permissions.user']));
    }

    public function update(Request $request, string $id): DocumentResource|JsonResponse
    {
        $data = $request->only(['title', 'content', 'content_format', 'color', 'icon']) + [
            'save_version' => $request->input('saveVersion', false),
            'change_description' => $request->input('changeDescription'),
        ];
        if ($request->has('parentId')) {
            $data['parent_id'] = $request->input('parentId');
        }

        try {
            $document = $this->documents->update($request->user(), $id, $data, $request->input('baseVersion') ?? trim((string) $request->header('If-Match'), '"'));
        } catch (DocumentVersionMismatch $failure) {
            if ($failure->missing) {
                return response()->json([
                    'error' => 'version_required',
                    'message' => 'Content updates must include the document version they are based on (baseVersion or If-Match).',
                    'currentVersion' => $failure->document->contentVersion(),
                ], 428);
            }

            return response()->json([
                'error' => 'version_conflict',
                'message' => $failure->getMessage(),
                'document' => new DocumentResource($failure->document->load('author')),
            ], 409);
        } catch (ValidationException $failure) {
            return response()->json(['message' => $failure->getMessage(), 'error' => 'document_move_cycle'], 422);
        }

        return new DocumentResource($document->load(['author', 'parent', 'permissions.user']));
    }

    public function destroy(Request $request, string $id): JsonResponse
    {
        $this->documents->trash($request->user(), $id);

        return response()->json(['success' => true]);
    }
}
