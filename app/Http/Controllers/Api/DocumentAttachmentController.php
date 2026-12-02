<?php

namespace App\Http\Controllers\Api;

use App\Domain\Docs\Application\DocumentAttachments;
use App\Http\Controllers\Controller;
use App\Models\DocumentAttachment;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Legacy attachment representation over the shared document attachment operations. */
class DocumentAttachmentController extends Controller
{
    public function __construct(private readonly DocumentAttachments $attachments) {}

    /** @return Collection<int, \App\Models\DocumentAttachment> */
    public function index(Request $request, string $documentId): Collection
    {
        return $this->attachments->query($request->user(), $documentId)->orderByDesc('created_at')->get();
    }

    public function store(Request $request, string $documentId): DocumentAttachment
    {
        return $this->attachments->upload($request->user(), $documentId, $request->file('file'));
    }

    public function destroy(Request $request, string $documentId, string $attachmentId): JsonResponse
    {
        $this->attachments->delete($request->user(), $documentId, $attachmentId);

        return response()->json(['success' => true]);
    }
}
