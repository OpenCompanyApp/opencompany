<?php

namespace App\Http\Controllers;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Files\Application\ManageWorkspaceFiles;
use App\Models\User;
use App\Models\WorkspaceFile;
use Illuminate\Http\Request;
use Symfony\Component\HttpFoundation\StreamedResponse;

/**
 * Redeems historical file links stored in Telegram messages and transcripts.
 * The file determines its workspace. The caller must still be a current member
 * before the domain reads bytes from storage.
 */
class TelegramFileDownloadController
{
    public function __invoke(
        Request $request,
        string $file,
        AuthorizationService $authorization,
        ManageWorkspaceFiles $files,
    ): StreamedResponse {
        $actor = $request->user();
        abort_unless($actor instanceof User && $actor->isHuman() && strlen($file) <= 255, 404);

        $model = WorkspaceFile::query()->whereIn('workspace_id', $actor->workspaces()->select('workspaces.id'))
            ->where('is_folder', false)->findOrFail($file);
        $workspace = $actor->workspaces()->where('workspaces.id', $model->workspace_id)->firstOrFail();
        $authorization->authorize($actor, 'workspace.read', $workspace, workspace: $workspace);
        $contents = $files->contents($model);

        return response()->streamDownload(static function () use ($contents): void {
            echo $contents;
        }, $model->name, [
            'Content-Type' => $model->mime_type ?? 'application/octet-stream',
            'Cache-Control' => 'private, no-store',
        ]);
    }
}
