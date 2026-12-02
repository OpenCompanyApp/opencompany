<?php

namespace App\Http\Controllers\Api\V1\Account;

use App\Domain\Chat\Telegram\Application\TelegramMiniApp;
use App\Domain\Chat\Telegram\Application\TelegramMiniAppFailure;
use App\Http\Api\V1\ApiProblem;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\Account\TelegramCommandRequest;
use App\Http\Requests\V1\Account\TelegramLaunchRequest;
use App\Http\Requests\V1\Account\TelegramPanelRequest;
use App\Http\Requests\V1\Account\TelegramWorkspaceListRequest;
use App\Http\Resources\V1\Account\TelegramContextResource;
use App\Http\Resources\V1\Account\TelegramPanelResource;
use App\Http\Resources\V1\Account\TelegramWorkspaceResource;
use App\Http\Resources\V1\CursorResourceCollection;
use Illuminate\Http\Response;
use Illuminate\Support\Arr;

/** Adapts the stateless Telegram operations to the v1 envelope and status codes. */
class TelegramMiniAppController
{
    public function __construct(private readonly TelegramMiniApp $miniApp) {}

    public function workspaces(TelegramWorkspaceListRequest $request): CursorResourceCollection
    {
        return new CursorResourceCollection(
            $this->execute(fn () => $this->miniApp->discover(
                $request->validated('init_data'), $request->limit(), $request->workspaceCursor(),
            )),
            TelegramWorkspaceResource::class,
        );
    }

    public function context(TelegramLaunchRequest $request, string $workspace): TelegramContextResource
    {
        return new TelegramContextResource($this->execute(fn () => $this->miniApp->session(
            $request->validated() + ['workspace_id' => $workspace],
            v1: true,
        )));
    }

    public function panel(TelegramPanelRequest $request, string $workspace, string $panel): TelegramPanelResource
    {
        return new TelegramPanelResource($this->execute(fn () => $this->miniApp->panel(
            $request->validated() + ['workspace_id' => $workspace, 'panel' => $panel],
            v1: true,
        ))['data']);
    }

    public function command(TelegramCommandRequest $request, string $workspace, IdempotentReplay $replay): Response
    {
        $data = $request->commandData($workspace);
        if (! in_array($data['action'], ['run_routine', 'retry_telegram_delivery', 'replay_telegram_receipt'], true)) {
            $this->execute(fn () => $this->miniApp->action($data, v1: true));

            return response()->noContent();
        }

        return $this->execute(function () use ($request, $data, $workspace, $replay): Response {
            $command = $this->miniApp->prepareReplayableCommand($data);

            return $replay->runForActor(
                $request,
                $command['actor_id'],
                $workspace,
                Arr::except($data, ['init_data', 'workspace_id']),
                function () use ($command): Response {
                    ($command['operation'])();

                    return response()->noContent(202);
                },
            );
        });
    }

    /** Conceal foreign targets and keep internal exception details out of the v1 response. */
    private function execute(callable $operation): mixed
    {
        try {
            return $operation();
        } catch (TelegramMiniAppFailure $failure) {
            $code = $failure->details['error'];
            if ($failure->status === 404 && $code !== 'telegram_mini_app_disabled') {
                abort(404);
            }

            [$status, $message] = match ($code) {
                'invalid_init_data' => [401, 'Open the Mini App from Telegram to refresh your signed launch data.'],
                'telegram_user_not_linked' => [403, 'Link your OpenCompany account with /link in Telegram.'],
                'telegram_mini_app_disabled' => [404, 'The Telegram Mini App is disabled.'],
                'telegram_approval_already_resolved', 'telegram_invalid_task_transition' => [409, 'This item has already changed state. Refresh the panel and try again.'],
                'telegram_delivery_retry_failed', 'telegram_receipt_replay_failed' => [409, 'The Telegram operation could not be completed. Refresh the panel and check its current status.'],
                default => [$failure->status, $failure->status === 403 ? 'This command is forbidden.' : 'The command is invalid.'],
            };

            throw new ApiProblem($status, $code, $message);
        }
    }
}
