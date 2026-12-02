<?php

namespace App\Domain\Docs\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\Document;
use App\Models\DocumentAttachment;
use App\Models\User;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use RuntimeException;
use Throwable;

/**
 * Attachments belong to the authorized document. The shared storage layout
 * stays compatible with existing attachments and archives during migration.
 */
class DocumentAttachments
{
    public function __construct(
        private readonly Documents $documents,
        private readonly AuthorizationService $authorization,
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
        $path = $file->store(workspace()->id.'/document-attachments', 'public');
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
                'url' => '/storage/'.$path,
            ]);
        } catch (Throwable $failure) {
            Storage::disk('public')->delete($path);
            throw $failure;
        }

        return $attachment->load('uploadedBy');
    }

    public function delete(User $actor, string $id, string $attachmentId): void
    {
        $attachment = $this->query($actor, $id, 'document.write')->findOrFail($attachmentId);
        if (! Storage::disk('public')->delete($this->path($attachment))) {
            throw new RuntimeException('Could not remove the document attachment.');
        }

        $attachment->delete();
    }

    /** Redeem a signed grant against the original actor's current access. */
    public function redeem(string $workspaceId, string $documentId, string $attachmentId, string $actorId): DocumentAttachment
    {
        $document = Document::query()->where('workspace_id', $workspaceId)->findOrFail($documentId);
        $actor = User::query()->findOrFail($actorId);
        $this->authorization->authorize($actor, 'document.read', $document, workspace: $document->workspace);

        return $document->attachments()->findOrFail($attachmentId);
    }

    /** Resolve the stored public-disk key from the legacy attachment record. */
    public function path(DocumentAttachment $attachment): string
    {
        return Str::after($attachment->url, '/storage/');
    }
}
