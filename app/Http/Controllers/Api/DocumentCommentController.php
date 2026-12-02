<?php

namespace App\Http\Controllers\Api;

use App\Domain\Docs\Application\DocumentComments;
use App\Http\Controllers\Controller;
use App\Models\DocumentComment;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Legacy comment representation over the shared document comment operations. */
class DocumentCommentController extends Controller
{
    public function __construct(private readonly DocumentComments $comments) {}

    /** @return Collection<int, DocumentComment> */
    public function index(Request $request, string $documentId): Collection
    {
        return $this->comments->query($request->user(), $documentId)->with('parent')->orderBy('created_at')->get();
    }

    public function store(Request $request, string $documentId): DocumentComment
    {
        try {
            return $this->comments->create($request->user(), $documentId, $request->input('content'), $request->input('parentId'));
        } catch (ModelNotFoundException $failure) {
            if ($failure->getModel() !== DocumentComment::class) {
                throw $failure;
            }

            abort(422, 'The comment replied to is not on this document.');
        }
    }

    public function update(Request $request, string $documentId, string $commentId): DocumentComment
    {
        return $this->comments->update($request->user(), $documentId, $commentId, $request->only(['content', 'resolved']));
    }

    public function destroy(Request $request, string $documentId, string $commentId): JsonResponse
    {
        $this->comments->delete($request->user(), $documentId, $commentId);

        return response()->json(['success' => true]);
    }
}
