<?php

namespace App\Http\Controllers\Api;

use App\Domain\Docs\Application\DocumentAttachments;
use App\Http\Controllers\Controller;
use App\Models\DocumentAttachment;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;

/** Legacy attachment representation over the shared document attachment operations. */
class DocumentAttachmentController extends Controller
{
    public function __construct(private readonly DocumentAttachments $attachments) {}

    /** @return list<array<string, mixed>> */
    public function index(Request $request, string $documentId): array
    {
        return $this->attachments->query($request->user(), $documentId)->orderByDesc('created_at')->get()
            ->map($this->present(...))->all();
    }

    public function store(Request $request, string $documentId): JsonResponse
    {
        $attachment = $this->attachments->upload($request->user(), $documentId, $request->file('file'));

        return response()->json($this->present($attachment), 201);
    }

    public function destroy(Request $request, string $documentId, string $attachmentId): JsonResponse
    {
        $this->attachments->delete($request->user(), $documentId, $attachmentId);

        return response()->json(['success' => true]);
    }
    /** @return array<string, mixed> */
    private function present(DocumentAttachment $attachment): array
    {
        return array_replace($attachment->toArray(), ['url' => route('api.v1.docs.attachments.download', [
            'workspace' => workspace()->id,
            'document' => $attachment->document_id,
            'attachment' => $attachment->id,
        ], absolute: false)]);
    }
}
