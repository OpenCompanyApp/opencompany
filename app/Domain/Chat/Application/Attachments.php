<?php

namespace App\Domain\Chat\Application;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\Channel;
use App\Models\MessageAttachment;
use App\Models\User;
use App\Models\WorkspaceFile;
use App\Services\FileSystemService;
use Illuminate\Http\UploadedFile;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Symfony\Component\HttpFoundation\StreamedResponse;

/** Owns staged chat uploads and authorized reads of current and historical attachments. */
class Attachments
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly FileSystemService $files,
    ) {}

    /** Authorize before storing bytes. Roll back the file if the metadata write fails. */
    public function stage(User $actor, Channel $channel, UploadedFile $file, bool $legacy = false): MessageAttachment
    {
        $this->authorization->authorize($actor, 'channel.post', $channel);
        $disk = $legacy ? 'public' : 'local';
        $path = $file->store("{$channel->workspace_id}/message-attachments", $disk);
        if ($path === false) {
            throw new \RuntimeException('Chat attachment could not be stored.');
        }

        try {
            return MessageAttachment::create([
                'id' => Str::uuid()->toString(),
                'channel_id' => $channel->id,
                'filename' => basename($path),
                'original_name' => Str::limit($file->getClientOriginalName(), 255, ''),
                'mime_type' => $file->getMimeType() ?? 'application/octet-stream',
                'size' => $file->getSize(),
                'url' => $legacy ? '/storage/'.$path : $path,
                'uploaded_by_id' => $actor->id,
            ]);
        } catch (\Throwable $failure) {
            Storage::disk($disk)->delete($path);
            throw $failure;
        }
    }

    /**
     * Resolve through either the parent message or the staged channel. Signed
     * links carry the same scope in the path. Callers authorize the channel first.
     */
    public function resolve(Channel $channel, string $id, ?User $actor): MessageAttachment
    {
        return MessageAttachment::query()
            ->where(fn ($query) => $query
                ->whereHas('message', fn ($message) => $message->where('channel_id', $channel->id))
                ->orWhere(fn ($staged) => $staged->whereNull('message_id')->where('channel_id', $channel->id)
                    ->when($actor !== null, fn ($own) => $own->where('uploaded_by_id', $actor->id))))
            ->findOrFail($id);
    }

    /** Stream only supported storage locations without following any URL stored in the record. */
    public function download(Channel $channel, MessageAttachment $attachment): StreamedResponse
    {
        $location = $attachment->url;
        if (preg_match('#^/api/files/([a-zA-Z0-9-]+)/download$#D', $location, $match)) {
            $file = WorkspaceFile::query()->where('workspace_id', $channel->workspace_id)->findOrFail($match[1]);
            abort_if($file->is_folder, 404);
            $disk = $this->files->getDiskForFile($file);
            $path = $file->storage_path;
        } else {
            $public = str_starts_with($location, '/storage/');
            $path = $public ? substr($location, strlen('/storage/')) : $location;
            abort_unless($path === "{$channel->workspace_id}/message-attachments/{$attachment->filename}", 404);
            $disk = Storage::disk($public ? 'public' : 'local');
        }

        abort_unless($disk->exists($path), 404);
        $stream = $disk->readStream($path);
        abort_unless(is_resource($stream), 404);

        return response()->streamDownload(function () use ($stream): void {
            try {
                fpassthru($stream);
            } finally {
                fclose($stream);
            }
        }, $attachment->original_name, [
            'Content-Type' => 'application/octet-stream',
            'X-Content-Type-Options' => 'nosniff',
            'Cache-Control' => 'private, no-store',
        ]);
    }
}
