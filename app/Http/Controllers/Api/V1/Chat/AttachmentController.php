<?php

namespace App\Http\Controllers\Api\V1\Chat;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Chat\Application\Attachments;
use App\Domain\Chat\Application\Channels;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Chat\UploadAttachmentRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Chat\AttachmentResource;
use App\Http\Resources\V1\Chat\DownloadLinkResource;
use App\Models\Channel;
use App\Models\Workspace;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\URL;
use Illuminate\Support\Str;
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
            ], absolute: false),
            'expires_at' => $expires,
        ]);
    }

    /**
     * The signed route cannot enter the authenticated workspace middleware.
     * Apply the equivalent session workspace check unless the URL grants the
     * request visibility of the exact workspace, channel and attachment.
     */
    public function download(EmptyRequest $request, string $workspace, string $channel, string $attachment, AuthorizationService $authorization): StreamedResponse
    {
        abort_unless(Str::isUuid($workspace), 404);
        $signed = $request->query->has('signature');
        if ($signed) {
            abort_unless($request->hasValidSignature(absolute: false), 403);
            $scope = Workspace::findOrFail($workspace);
            $actor = null;
        } else {
            $actor = $request->user('sanctum');
            abort_if($actor === null, 401);
            abort_unless($actor->isHuman(), 404);
            $scope = $actor->workspaces()->whereKey($workspace)->firstOrFail();
        }

        $resolved = Channel::forWorkspace($scope)->findOrFail($channel);
        if ($actor !== null) {
            $authorization->authorize($actor, 'channel.read', $resolved, workspace: $scope);
        }
        $file = $this->attachments->resolve($resolved, $attachment, $actor);

        return $this->attachments->download($resolved, $file);
    }
}
