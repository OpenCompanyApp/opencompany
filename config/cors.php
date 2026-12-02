<?php

return [
    'paths' => ['api/v1/*'],
    'allowed_methods' => ['*'],
    'allowed_origins' => array_values(array_filter(array_map('trim', explode(',', (string) env('CORS_ALLOWED_ORIGINS', ''))))),
    'allowed_origins_patterns' => [],
    'allowed_headers' => ['*'],
    'exposed_headers' => ['ETag', 'Retry-After', 'Deprecation', 'Sunset', 'Link'],
    'max_age' => 0,
    'supports_credentials' => false,
];
