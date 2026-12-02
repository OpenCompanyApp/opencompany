<?php

namespace App\Http\Resources\V1\Work;

use App\Domain\Vfs\OpenCompany\Approvals\VfsSecretRedactor;
use Illuminate\Support\Str;

/**
 * Normalizes runtime-owned trace keys at the HTTP boundary. Tool arguments,
 * return values and provider data remain opaque and retain their original
 * keys. The persisted checkpoint still has the shape the runtime expects.
 */
final class TaskTrace
{
    /**
     * @param  array<string, mixed>|null  $metadata
     * @return array<string, mixed>|null
     */
    public static function step(?array $metadata): ?array
    {
        if (is_array($metadata['code_meta'] ?? null)) {
            $code = self::snakeKeys($metadata['code_meta']);
            if (is_array($code['error'] ?? null)) {
                $code['error'] = self::snakeKeys($code['error']);
            }
            if (is_array($code['effects'] ?? null)) {
                $code['effects'] = self::snakeKeys($code['effects']);
            }
            $code['bridge_calls'] = self::bridgeCalls($code['bridge_calls'] ?? []);

            // Durations have units in the public contract regardless of the
            // older key used by the Ruby runtime result.
            $code['execution_time_ms'] = $code['execution_time_ms'] ?? $code['execution_time'] ?? null;
            $code['cpu_time_ms'] = $code['cpu_time_ms'] ?? $code['cpu_time'] ?? null;
            unset($code['execution_time'], $code['cpu_time']);
            $metadata['code_meta'] = $code;
        }

        return VfsSecretRedactor::redact($metadata);
    }

    /**
     * @param  array<string, mixed>|null  $result
     * @return array<string, mixed>|null
     */
    public static function result(?array $result): ?array
    {
        if (is_array($result['bridge_calls'] ?? null)) {
            $result['bridge_calls'] = self::bridgeCalls($result['bridge_calls']);
        }
        foreach (['effects', 'error'] as $field) {
            if (is_array($result[$field] ?? null)) {
                $result[$field] = self::snakeKeys($result[$field]);
            }
        }

        return VfsSecretRedactor::redact($result);
    }

    /** @return list<array<string, mixed>> */
    private static function bridgeCalls(mixed $calls): array
    {
        if (! is_array($calls)) {
            return [];
        }

        return array_values(array_map(self::snakeKeys(...), array_filter($calls, is_array(...))));
    }

    /**
     * @param  array<string, mixed>  $record
     * @return array<string, mixed>
     */
    private static function snakeKeys(array $record): array
    {
        $normalized = [];
        foreach ($record as $key => $value) {
            $normalized[Str::snake((string) $key)] = $value;
        }

        return $normalized;
    }
}
