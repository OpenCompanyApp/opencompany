<?php

namespace App\Domain\Integrations\Application;

use App\Models\AppSetting;
use App\Models\Workspace;
use App\Services\Memory\DocumentIndexingService;
use Illuminate\Support\Facades\DB;

/** Resolves workspace memory defaults and saves overrides as a single unit. */
class ManageMemorySettings
{
    /** @return array<string, mixed> */
    public function read(): array
    {
        $defaults = AppSetting::defaults()['memory'];
        $overrides = array_intersect_key(AppSetting::getByCategory('memory'), $defaults);

        return array_replace($defaults, array_filter($overrides, fn (mixed $value): bool => $value !== null));
    }

    /**
     * Commit model changes with any vector reset so no incompatible embedding
     * is visible after the configuration changes. Other workspaces stay intact.
     *
     * @param  array<string, mixed>  $settings
     * @return bool Whether existing vectors were invalidated.
     */
    public function update(array $settings): bool
    {
        return DB::transaction(function () use ($settings): bool {
            Workspace::query()->lockForUpdate()->findOrFail(workspace()->id);
            $previous = $this->read()['memory_embedding_model'];
            $next = $settings['memory_embedding_model'] ?? $previous;
            AppSetting::setMany($settings, 'memory');

            if ($previous !== $next) {
                DocumentIndexingService::resetEmbeddings(workspace()->id);
            }

            return $previous !== $next;
        });
    }
}
