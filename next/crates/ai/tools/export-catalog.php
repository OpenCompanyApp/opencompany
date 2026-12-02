<?php

declare(strict_types=1);

/**
 * Export the merged OpenCompany catalog without bootstrapping Laravel.
 * The wire metadata here records SDK differences that are independent of model releases.
 */
$crate = dirname(__DIR__);
$catalog = dirname($crate, 3).'/app/Domain/Ai/Catalog';
$providers = array_replace_recursive(
    require $catalog.'/generated/providers.php',
    require $catalog.'/overrides/providers.php',
);

foreach ($providers as $id => &$provider) {
    $provider['id'] = $id;
    $provider['name'] ??= $id;
    $provider['auth'] ??= 'api_key';
    $provider['default_model'] ??= array_key_first($provider['models'] ?? []);
    // Rust's live GLM 5.1 chat and tool streams are exercised in tests/live_glm.rs.
    // PHP still selects collected chat for this model.
    if ($id === 'z' && isset($provider['models']['glm-5.1'])) {
        $provider['models']['glm-5.1']['supports_streaming'] = true;
    }
    $provider['models'] = (object) ($provider['models'] ?? []);
    $replacements = [];
    foreach ($provider['alias_model_replacements'] ?? [] as $alias => $prefixes) {
        $replacements[strtolower($alias)] = [];
        foreach ($prefixes as $prefix => $replacement) {
            $replacements[strtolower($alias)][] = [(string) $prefix, $replacement];
        }
    }
    $provider['alias_model_replacements'] = (object) $replacements;
    $provider['cache_options'] = (object) ($provider['cache_options'] ?? []);

    if ($provider['api_format'] === 'openai_compat') {
        $provider['chat_options'] = [
            'stream_usage' => in_array($id, ['openai', 'deepseek', 'groq', 'mistral', 'openrouter', 'xai', 'z', 'z-api'], true),
            'max_completion_tokens' => $id === 'openai',
            'thinking_style' => match ($id) {
                'z', 'z-api', 'deepseek', 'kimi', 'kimi-coding', 'mimo', 'mimo-api' => 'typed',
                'alibaba' => 'enable_thinking',
                default => 'none',
            },
            'replay_reasoning_details' => $id === 'openrouter',
            'replay_reasoning_content' => in_array($id, ['deepseek', 'z', 'z-api', 'kimi', 'kimi-coding', 'mimo', 'mimo-api'], true),
        ];
    }

    // Keep embedding traffic on the general API instead of routing it through the coding plan.
    if ($id === 'z') {
        $provider['supports_embeddings'] = false;
    }
}
unset($provider);

$json = json_encode((object) $providers, JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE)."\n";
if (file_put_contents($crate.'/catalog/providers.json', $json) === false) {
    exit(1);
}
