<?php

namespace App\Http\Controllers\Api\V1\Chat;

use App\Domain\Chat\Application\Attachments;
use App\Domain\Chat\Application\Channels;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Chat\UploadAttachmentRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Chat\AttachmentResource;
use App\Http\Resources\V1\Chat\DownloadLinkResource;
use App\Models\User;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\URL;
use Symfony\Component\HttpFoundation\StreamedResponse;

/** Attachment staging and scoped downloads, with a signed URL for native clients. */
class AttachmentController
{
    public function __construct(private readonly Attachments $attachments) {}

    public function store(UploadAttachmentRequest $request, string $workspace, string $channel, Channels $channels): JsonResponse
    {
        $actor = $request->actor();
        $resolved = $channels->resolve($actor, $channel, 'channel.post');

        return app(IdempotentReplay::class)->run($request, function () use ($actor, $resolved, $request): JsonResponse {
            $file = $this->attachments->stage($actor, $resolved, $request->file('file'));

            return (new AttachmentResource($file))->response()->setStatusCode(201);
        });
    }

    public function link(EmptyRequest $request, string $workspace, string $channel, string $attachment, Channels $channels): DownloadLinkResource
    {
        $actor = $request->actor();
        $this->attachments->resolve($channels->resolve($actor, $channel), $attachment, $actor);
        $expires = now()->addMinutes(5);

        return new DownloadLinkResource([
            'url' => URL::temporarySignedRoute('api.v1.chat.attachments.download', $expires, [
                'workspace' => $workspace,
                'channel' => $channel,
                'attachment' => $attachment,
                'actor' => (string) $actor->id,
            ], absolute: false),
            'expires_at' => $expires,
        ]);
    }

    /** A signed URL delegates authentication to its issuer and rechecks access at redemption. */
    public function download(EmptyRequest $request, string $workspace, string $channel, string $attachment): StreamedResponse
    {
        if ($request->query->has('signature')) {
            abort_unless($request->hasValidSignature(absolute: false), 403);
            $issuer = $request->query('actor');
            abort_unless(is_string($issuer) && $issuer !== '', 404);
            $actor = User::query()->findOrFail($issuer);
        } else {
            $actor = $request->user('sanctum');
            abort_if($actor === null, 401);
        }

        return $this->attachments->open($actor, $workspace, $channel, $attachment);
    }
}
