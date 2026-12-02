<?php

namespace App\Http\Controllers\Api\V1\Docs;

use App\Domain\Docs\Application\DocumentAttachments;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Docs\DocumentCursorRequest;
use App\Http\Requests\V1\Docs\UploadAttachmentRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Docs\AttachmentDownloadGrantResource;
use App\Http\Resources\V1\Docs\DocumentAttachmentResource;
use App\Models\DocumentAttachment;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Facades\URL;
use Symfony\Component\HttpFoundation\StreamedResponse;

/** Carries attachment metadata and bytes without exposing the underlying storage URL. */
class DocumentAttachmentController
{
    public function __construct(private readonly DocumentAttachments $attachments) {}

    public function index(DocumentCursorRequest $request, string $workspace, string $document): CursorResourceCollection
    {
        $cursor = $request->documentCursor();
        $page = $this->attachments->query($request->actor(), $document)
            ->orderBy('id')->cursorPaginate($request->limit(), ['*'], 'cursor', $cursor);

        return new CursorResourceCollection($page, DocumentAttachmentResource::class);
    }

    public function store(UploadAttachmentRequest $request, string $workspace, string $document): JsonResponse
    {
        $this->attachments->query($request->actor(), $document, 'document.write');

        return app(IdempotentReplay::class)->run($request, function () use ($request, $document): JsonResponse {
            /** @var UploadedFile $file */
            $file = $request->validated('file');
            $attachment = $this->attachments->upload($request->actor(), $document, $file);

            return (new DocumentAttachmentResource($attachment))->response()->setStatusCode(201);
        });
    }

    public function show(EmptyRequest $request, string $workspace, string $document, string $attachment): DocumentAttachmentResource
    {
        return new DocumentAttachmentResource($this->attachments->query($request->actor(), $document)->findOrFail($attachment));
    }

    public function download(EmptyRequest $request, string $workspace, string $document, string $attachment): StreamedResponse
    {
        return $this->stream($this->attachments->query($request->actor(), $document)->findOrFail($attachment));
    }

    public function grant(EmptyRequest $request, string $workspace, string $document, string $attachment): AttachmentDownloadGrantResource
    {
        $file = $this->attachments->query($request->actor(), $document)->findOrFail($attachment);
        $expiration = now()->addMinutes(5)->startOfSecond();

        return new AttachmentDownloadGrantResource([
            'url' => URL::temporarySignedRoute('api.v1.docs.attachments.redeem', $expiration, [
                'workspace' => $workspace,
                'document' => $document,
                'attachment' => $file->id,
                'actor' => (string) $request->actor()->id,
            ]),
            'expires_at' => $expiration,
        ]);
    }

    public function redeem(EmptyRequest $request, string $workspace, string $document, string $attachment): StreamedResponse
    {
        // Signature middleware authenticates these parameters before they are used.
        return $this->stream($this->attachments->redeem($workspace, $document, $attachment, $request->string('actor')->toString()));
    }

    public function destroy(EmptyRequest $request, string $workspace, string $document, string $attachment): Response
    {
        $this->attachments->delete($request->actor(), $document, $attachment);

        return response()->noContent();
    }

    private function stream(DocumentAttachment $attachment): StreamedResponse
    {
        $disk = Storage::disk('public');
        $path = $this->attachments->path($attachment);
        abort_unless($disk->exists($path), 404);

        return $disk->download($path, $attachment->original_name, [
            'Content-Type' => $attachment->mime_type,
            'X-Content-Type-Options' => 'nosniff',
            'Cache-Control' => 'private, no-store',
        ]);
    }
}
