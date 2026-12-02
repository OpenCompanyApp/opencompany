<?php

namespace Tests\Support;

use Illuminate\Testing\TestResponse;
use Opis\JsonSchema\Errors\ErrorFormatter;
use Opis\JsonSchema\Validator;
use stdClass;
use Symfony\Component\Yaml\Yaml;

/**
 * Checks the concrete status, headers, media type and JSON Schema 2020-12
 * response of a Laravel request against the published OpenAPI operation.
 */
trait AssertsOpenApi
{
    private static ?stdClass $openApi = null;

    protected function openApi(): stdClass
    {
        return self::$openApi ??= Yaml::parseFile(
            base_path('api/openapi/dist/openapi.yaml'), Yaml::PARSE_OBJECT_FOR_MAP,
        );
    }

    /** Pass the spec's relative path template, including any {path_parameter} placeholders. */
    protected function assertOpenApi(TestResponse $response, string $method, string $path, int $status): TestResponse
    {
        $response->assertStatus($status);
        $operation = $this->openApi()->paths->{$path}->{strtolower($method)} ?? null;
        self::assertNotNull($operation, "No OpenAPI operation for {$method} {$path}");
        $definition = $operation->responses->{(string) $status} ?? $operation->responses->default ?? null;
        self::assertNotNull($definition, "No OpenAPI response for {$method} {$path} {$status}");
        $definition = $this->resolveOpenApiRef($definition);

        foreach ($definition->headers ?? [] as $name => $header) {
            $header = $this->resolveOpenApiRef($header);
            if ($header->required ?? false) {
                $response->assertHeader($name);
            }
            $value = $response->headers->get($name);
            if ($value !== null && isset($header->schema)) {
                $this->validateOpenApiValue($header->schema, ($header->schema->type ?? '') === 'integer' && ctype_digit($value)
                    ? (int) $value : $value);
            }
        }

        if (! isset($definition->content)) {
            self::assertSame('', $response->getContent());

            return $response;
        }

        $mediaType = trim(explode(';', (string) $response->headers->get('Content-Type'), 2)[0]);
        $schema = $definition->content->{$mediaType}->schema ?? null;
        self::assertNotNull($schema, "No OpenAPI schema for media type {$mediaType}");

        if ($mediaType === 'application/json' || str_ends_with($mediaType, '+json')) {
            $this->validateOpenApiValue($schema, json_decode($response->getContent(), flags: JSON_THROW_ON_ERROR));
        }

        return $response;
    }

    private function resolveOpenApiRef(stdClass $node): stdClass
    {
        while (isset($node->{'$ref'})) {
            $reference = $node->{'$ref'};
            self::assertStringStartsWith('#/', $reference);
            $node = $this->openApi();
            foreach (explode('/', substr($reference, 2)) as $segment) {
                $node = $node->{strtr($segment, ['~1' => '/', '~0' => '~'])};
            }
        }

        return $node;
    }

    private function validateOpenApiValue(stdClass $schema, mixed $value): void
    {
        // Keep the bundled component pointers in scope for nested schema refs.
        $root = (object) [
            '$schema' => 'https://json-schema.org/draft/2020-12/schema',
            'components' => $this->openApi()->components,
            'allOf' => [$schema],
        ];
        $result = (new Validator)->validate($value, $root);
        self::assertTrue($result->isValid(), $result->isValid()
            ? ''
            : json_encode((new ErrorFormatter)->format($result->error()), flags: JSON_THROW_ON_ERROR));
    }
}
