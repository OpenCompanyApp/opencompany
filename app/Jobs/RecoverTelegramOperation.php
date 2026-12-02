<?php

namespace App\Jobs;

use App\Domain\Chat\Telegram\Application\TelegramOperationsService;
use App\Models\TelegramDelivery;
use App\Models\TelegramUpdateReceipt;
use Illuminate\Contracts\Queue\ShouldQueue;
use Illuminate\Foundation\Queue\Queueable;

/**
 * Execute an accepted Mini App repair against its verified stored target.
 * The domain claims the attempt before making Telegram calls. A worker
 * failure must not silently repeat a send whose provider outcome is unknown.
 */
class RecoverTelegramOperation implements ShouldQueue
{
    use Queueable;

    public int $tries = 1;

    private string $targetId;

    private string $workspaceId;

    private string $settingId;

    private bool $delivery;

    private int $generation;

    public function __construct(TelegramDelivery|TelegramUpdateReceipt $target, private bool $initialDelivery = false)
    {
        $this->targetId = $target->id;
        $this->workspaceId = $target->workspace_id;
        $this->settingId = $target->integration_setting_id;
        $this->delivery = $target instanceof TelegramDelivery;
        $this->generation = (int) ($target instanceof TelegramDelivery ? $target->attempts : $target->retry_count);
    }

    /** Re-resolve the accepted target in the same workspace and integration. */
    public function handle(TelegramOperationsService $operations): void
    {
        if ($this->delivery) {
            $delivery = TelegramDelivery::query()->where('workspace_id', $this->workspaceId)
                ->where('integration_setting_id', $this->settingId)->find($this->targetId);
            if ($delivery !== null && (int) $delivery->attempts === $this->generation && $delivery->integrationSetting?->enabled) {
                $operations->retryDelivery($delivery, $this->initialDelivery);
            }

            return;
        }

        $receipt = TelegramUpdateReceipt::query()->where('workspace_id', $this->workspaceId)
            ->where('integration_setting_id', $this->settingId)->find($this->targetId);
        if ($receipt !== null && (int) $receipt->retry_count === $this->generation && $receipt->integrationSetting?->enabled) {
            $operations->replayReceipt($receipt);
        }
    }
}
