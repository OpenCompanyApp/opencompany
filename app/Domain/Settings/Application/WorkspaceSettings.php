<?php

namespace App\Domain\Settings\Application;

use App\Models\AppSetting;
use App\Services\Memory\DocumentIndexingService;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;

/** Stores settings in the already-authorized workspace bound by the caller. */
class WorkspaceSettings
{
    /**
     * Updates known keys and returns whether this workspace's embedding vectors were reset.
     *
     * @param  array<string, mixed>  $settings
     */
    public function update(string $category, array $settings): bool
    {
        $defaults = AppSetting::defaults();

        // Only allow known keys for the category
        $allowedKeys = array_keys($defaults[$category] ?? []);
        $filtered = array_intersect_key($settings, array_flip($allowedKeys));

        // Detect if the embedding model is being changed
        $embeddingModelChanged = false;
        if ($category === 'memory' && isset($filtered['memory_embedding_model'])) {
            // Documents may already have vectors from the default before anyone saves an override.
            $currentModel = AppSetting::getValue('memory_embedding_model') ?? $defaults['memory']['memory_embedding_model'];
            if ($currentModel !== $filtered['memory_embedding_model']) {
                $embeddingModelChanged = true;
            }
        }

        // An explicitly cleared setting inherits its default. The stored JSON
        // column cannot hold SQL NULL, so remove the override within this tenant.
        $cleared = array_filter($filtered, static fn (mixed $value): bool => $value === null);
        if ($cleared !== []) {
            AppSetting::forWorkspace()->where('category', $category)->whereIn('key', array_keys($cleared))->delete();
        }
        AppSetting::setMany(array_diff_key($filtered, $cleared), $category);

        // Reset embedding data when the model changes — old vectors are
        // incompatible with the new model's vector space.
        if ($embeddingModelChanged) {
            DocumentIndexingService::resetEmbeddings(workspace()->id);
            Log::info('Embedding model changed, embedding data reset', [
                'new_model' => $filtered['memory_embedding_model'],
            ]);
        }

        return $embeddingModelChanged;
    }

    /**
     * Apply a settings patch atomically so a failed category leaves the previous settings intact.
     *
     * @param  array<string, array<string, mixed>>  $categories
     * @return array<string, array<string, mixed>>
     */
    public function patch(array $categories): array
    {
        return DB::transaction(function () use ($categories): array {
            foreach ($categories as $category => $settings) {
                $this->update($category, $settings);
            }

            return AppSetting::allWithDefaults();
        });
    }
}
