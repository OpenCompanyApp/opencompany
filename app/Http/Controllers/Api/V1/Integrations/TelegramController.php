<?php

namespace App\Http\Controllers\Api\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Chat\Telegram\Application\TelegramAdministration;
use App\Domain\Chat\Telegram\Application\TelegramOperationsService;
use App\Domain\Chat\Telegram\Application\TelegramSetupService;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\CursorRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Requests\V1\Integrations\RepairTelegramRequest;
use App\Http\Requests\V1\V1Request;
use App\Http\Resources\V1\CursorResourceCollection;
use App\Http\Resources\V1\Integrations\TelegramDeliveryResource;
use App\Http\Resources\V1\Integrations\TelegramDiagnosticsResource;
use App\Http\Resources\V1\Integrations\TelegramProfileResource;
use App\Http\Resources\V1\Integrations\TelegramReceiptResource;
use App\Http\Resources\V1\Integrations\TelegramTestDeliveryResource;
use App\Models\IntegrationSetting;
use App\Models\TelegramDelivery;
use App\Models\TelegramIntegrationProfile;
use App\Models\TelegramUpdateReceipt;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Response;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/** Workspace Telegram bot administration over the app-owned chat services. */
class TelegramController
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly TelegramAdministration $admin,
        private readonly TelegramSetupService $setup,
        private readonly TelegramOperationsService $operations,
    ) {}

    public function diagnostics(EmptyRequest $request): TelegramDiagnosticsResource
    {
        $this->authorize($request, 'settings.read');

        return $this->diagnosticResource($this->admin->setting());
    }

    public function health(EmptyRequest $request): TelegramProfileResource
    {
        $this->authorize($request);
        $setting = $this->admin->setting();

        return $this->profileCommand(fn () => $this->setup->health($setting));
    }

    public function sync(EmptyRequest $request): TelegramProfileResource
    {
        $this->authorize($request);
        $setting = $this->admin->setting();

        return $this->profileCommand(fn () => $this->setup->syncBotCommandsAndProfile($setting));
    }

    public function registerWebhook(EmptyRequest $request): TelegramProfileResource
    {
        $this->authorize($request);
        $setting = $this->admin->setting();

        return $this->profileCommand(fn () => $this->setup->setupWebhook($setting));
    }

    public function rotateWebhookSecret(EmptyRequest $request): TelegramProfileResource
    {
        $this->authorize($request);
        $setting = $this->admin->setting();

        return $this->profileCommand(fn () => $this->setup->rotateWebhookSecret($setting));
    }

    public function testDelivery(EmptyRequest $request, IdempotentReplay $replay): JsonResponse
    {
        $this->authorize($request);
        $setting = $this->admin->setting();

        return $replay->run($request, function () use ($request, $setting): JsonResponse {
            $result = $this->admin->sendTest($request->actor(), $setting);
            if ($result === null) {
                throw ValidationException::withMessages(['telegram' => 'Link a Telegram account or start a private chat with the bot before sending a test message.']);
            }

            // Even a rejected send records a durable delivery the UI can retry.
            return (new TelegramTestDeliveryResource($result))->response();
        });
    }

    public function repair(RepairTelegramRequest $request): TelegramDiagnosticsResource
    {
        $this->authorize($request);
        $setting = $this->admin->setting();
        $result = $this->operations->repairLocalState($setting, $request->validated('actions', []));
        if (($result['webhook_repair']['success'] ?? null) === false) {
            throw ValidationException::withMessages(['telegram' => 'Telegram webhook repair did not complete.']);
        }

        return $this->diagnosticResource($setting);
    }

    public function receipts(CursorRequest $request): CursorResourceCollection
    {
        $this->authorize($request, 'settings.read');
        $setting = $this->admin->setting();

        return new CursorResourceCollection(
            TelegramUpdateReceipt::forWorkspace()->where('integration_setting_id', $setting->id)
                ->whereNotNull('received_at')->orderByDesc('received_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), ['*'], 'cursor', $this->cursor($request, 'received_at')),
            TelegramReceiptResource::class,
        );
    }

    public function deliveries(CursorRequest $request): CursorResourceCollection
    {
        $this->authorize($request, 'settings.read');
        $setting = $this->admin->setting();

        return new CursorResourceCollection(
            TelegramDelivery::forWorkspace()->where('integration_setting_id', $setting->id)
                ->whereNotNull('created_at')->orderByDesc('created_at')->orderByDesc('id')
                ->cursorPaginate($request->limit(), ['*'], 'cursor', $this->cursor($request, 'created_at')),
            TelegramDeliveryResource::class,
        );
    }

    public function replay(EmptyRequest $request, string $workspace, string $receipt): Response
    {
        $this->authorize($request);
        abort_unless(Str::isUuid($receipt), 404);
        $row = TelegramUpdateReceipt::forWorkspace()
            ->where('integration_setting_id', $this->admin->setting()->id)->findOrFail($receipt);

        try {
            $this->operations->replayReceipt($row);
        } catch (\Exception) {
            throw ValidationException::withMessages(['receipt' => 'Could not replay this Telegram receipt.']);
        }

        return response()->noContent();
    }

    public function retry(EmptyRequest $request, string $workspace, string $delivery): Response
    {
        $this->authorize($request);
        abort_unless(Str::isUuid($delivery), 404);
        $row = TelegramDelivery::forWorkspace()
            ->where('integration_setting_id', $this->admin->setting()->id)->findOrFail($delivery);

        try {
            $this->operations->retryDelivery($row);
        } catch (\Exception) {
            throw ValidationException::withMessages(['delivery' => 'Could not retry this Telegram delivery.']);
        }

        return response()->noContent();
    }

    /** @param callable(): array<string, mixed> $command */
    private function profileCommand(callable $command): TelegramProfileResource
    {
        try {
            $result = $command();
        } catch (\Exception) {
            // Upstream errors can include the Bot API URL with its token.
            $result = [];
        }

        if (! ($result['success'] ?? false)) {
            throw ValidationException::withMessages(['telegram' => 'Could not complete the Telegram operation.']);
        }

        return new TelegramProfileResource($result['profile'] ?? null);
    }

    private function diagnosticResource(IntegrationSetting $setting): TelegramDiagnosticsResource
    {
        return new TelegramDiagnosticsResource([
            'profile' => TelegramIntegrationProfile::forWorkspace()->where('integration_setting_id', $setting->id)->first(),
            'metrics' => $this->operations->metrics($setting),
            'repair_candidates' => $this->operations->repairCandidates($setting),
        ]);
    }

    private function cursor(CursorRequest $request, string $timeKey): ?string
    {
        return $request->cursor([
            $timeKey => static fn (mixed $value): bool => is_string($value)
                && preg_match('/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/D', $value) === 1,
            'id' => static fn (mixed $value): bool => is_string($value) && Str::isUuid($value),
        ]);
    }

    private function authorize(V1Request $request, string $action = 'settings.update'): void
    {
        $this->authorization->authorize($request->actor(), $action, workspace());
    }
}
