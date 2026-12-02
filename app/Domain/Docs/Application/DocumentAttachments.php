<?php

namespace App\Domain\Docs\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Files\Application\RedeemDownloadGrant;
use App\Models\Document;
use App\Models\DocumentAttachment;
use App\Models\User;
use App\Models\WorkspaceFile;
use App\Services\FileSystemService;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use RuntimeException;
use Symfony\Component\HttpFoundation\StreamedResponse;
use Throwable;

/**
 * Owns private storage and authorization for uploads belonging to documents.
 * Linked workspace files keep their own lifecycle.
 */
class DocumentAttachments
{
    public function __construct(
        private readonly Documents $documents,
        private readonly AuthorizationService $authorization,
        private readonly FileSystemService $files,
    ) {}

    /** @return HasMany<DocumentAttachment, Document> */
    public function query(User $actor, string $id, string $action = 'document.read'): HasMany
    {
        return $this->documents->authorized($actor, $id, $action)->attachments()->with('uploadedBy');
    }

    /** Authorize before writing bytes and remove an unclaimed file if recording it fails. */
    public function upload(User $actor, string $id, UploadedFile $file): DocumentAttachment
    {
        $attachments = $this->query($actor, $id, 'document.write');
        $path = $file->store(workspace()->id.'/document-attachments', 'attachments');
        if ($path === false) {
            throw new RuntimeException('Could not store the document attachment.');
        }

        try {
            $attachment = $attachments->create([
                'id' => Str::uuid()->toString(),
                'uploaded_by_id' => $actor->id,
                'filename' => $file->hashName(),
                'original_name' => $file->getClientOriginalName(),
                'mime_type' => $file->getMimeType() ?? 'application/octet-stream',
                'size' => $file->getSize(),
                'url' => $path,
            ]);
        } catch (Throwable $failure) {
            Storage::disk('attachments')->delete($path);
            throw $failure;
        }

        return $attachment->load('uploadedBy');
    }

    public function delete(User $actor, string $id, string $attachmentId): void
    {
        $attachment = $this->query($actor, $id, 'document.write')->findOrFail($attachmentId);
        if ($this->linkedFileId($attachment) === null
            && ! Storage::disk('attachments')->delete($this->path($attachment))) {
            throw new RuntimeException('Could not remove the document attachment.');
        }

        $attachment->delete();
    }

    /** Redeem a signed grant against the original actor's current access. */
    public function redeem(string $workspaceId, string $documentId, string $attachmentId, string $actorId): DocumentAttachment
    {
        [$workspace, $actor] = app(RedeemDownloadGrant::class)->issuer($workspaceId, $actorId);
        $document = Document::query()->where('workspace_id', $workspace->id)->findOrFail($documentId);
        $this->authorization->authorize($actor, 'document.read', $document, workspace: $workspace);

        return $document->attachments()->findOrFail($attachmentId);
    }

    /** Stream an attachment after its caller has authorized the owning document. */
    public function download(DocumentAttachment $attachment): StreamedResponse
    {
        $fileId = $this->linkedFileId($attachment);
        if ($fileId !== null) {
            $file = WorkspaceFile::query()->where('workspace_id', $attachment->document->workspace_id)
                ->where('is_folder', false)->findOrFail($fileId);
            $disk = $this->files->getDiskForFile($file);
            $path = $file->storage_path;
        } else {
            $disk = Storage::disk('attachments');
            $path = $this->path($attachment);
        }

        abort_unless(is_string($path) && $disk->exists($path), 404);
        $stream = $disk->readStream($path);
        abort_unless(is_resource($stream), 404);

        return response()->streamDownload(function () use ($stream): void {
            try {
                fpassthru($stream);
            } finally {
                fclose($stream);
            }
        }, $attachment->original_name, [
            'Content-Type' => $attachment->mime_type,
            'X-Content-Type-Options' => 'nosniff',
            'Cache-Control' => 'private, no-store',
        ]);
    }

    /** Reject pointers outside the document's own attachment namespace. */
    private function path(DocumentAttachment $attachment): string
    {
        $filename = $attachment->filename;
        $path = "{$attachment->document->workspace_id}/document-attachments/{$filename}";
        abort_unless($filename === basename($filename) && ! in_array($filename, ['', '.', '..'], true)
            && ! str_contains($filename, '\\') && $path === $attachment->url, 404);

        return $path;
    }

    private function linkedFileId(DocumentAttachment $attachment): ?string
    {
        return preg_match('#^/api/files/([a-zA-Z0-9-]+)/download$#D', $attachment->url, $match) ? $match[1] : null;
    }
}
