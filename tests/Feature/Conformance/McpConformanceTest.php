<?php

namespace Tests\Feature\Conformance;

use App\Services\Mcp\McpConfigImporter;
use App\Services\Mcp\McpResultNormalizer;
use App\Services\Mcp\McpSchemaTranslator;
use Illuminate\JsonSchema\JsonSchemaTypeFactory;
use Tests\TestCase;

/**
 * Records the PHP MCP adapters against fixed inputs.
 *
 * Three pure adapters are recorded: the input-schema translation (both shapes the
 * PHP agent stack used), the tool-result normalisation, and the config importer.
 * Nothing here touches the network or the database, so the outputs depend only on
 * the committed inputs. The same test checks the recorded outputs by default;
 * record mode is explicit so running the PHP suite cannot bless a changed contract.
 *
 * Cases the Rust client handles differently on purpose are not recorded here; the
 * README under tests/conformance/mcp lists them.
 */
final class McpConformanceTest extends TestCase
{
    /**
     * Inputs whose translation throws in PHP (a non-array where an array is required).
     * The Rust translator degrades to a string instead of failing; these are
     * recorded so the divergence is explicit.
     */
    private const SCHEMA_ERROR_CASES = [
        ['properties' => ['a' => 'string']],
        ['properties' => ['a' => ['type' => 'array', 'items' => true]]],
        ['properties' => ['a' => ['type' => 'string', 'description' => ['not', 'a', 'string']]]],
        ['properties' => ['a' => ['type' => 'string', 'enum' => 'json']], 'required' => ['a']],
        ['properties' => ['a' => ['type' => 'string']], 'required' => 'a'],
    ];

    public function test_schema_translation_vectors(): void
    {
        $factory = new JsonSchemaTypeFactory;

        $cases = [
            'string required with description' => [
                'type' => 'object',
                'properties' => ['query' => ['type' => 'string', 'description' => 'Search query']],
                'required' => ['query'],
            ],
            'optional and required siblings' => [
                'type' => 'object',
                'properties' => [
                    'required_field' => ['type' => 'string'],
                    'optional_field' => ['type' => 'string'],
                ],
                'required' => ['required_field'],
            ],
            'string with enum' => [
                'type' => 'object',
                'properties' => ['format' => ['type' => 'string', 'enum' => ['json', 'xml', 'csv'], 'description' => 'Output format']],
            ],
            'scalar types' => [
                'type' => 'object',
                'properties' => [
                    'count' => ['type' => 'integer'],
                    'temperature' => ['type' => 'number'],
                    'verbose' => ['type' => 'boolean'],
                ],
            ],
            'array of strings' => [
                'type' => 'object',
                'properties' => ['tags' => ['type' => 'array', 'items' => ['type' => 'string'], 'description' => 'Tags to filter by']],
            ],
            'array without items' => [
                'type' => 'object',
                'properties' => ['anything' => ['type' => 'array']],
            ],
            'nested object' => [
                'type' => 'object',
                'properties' => ['config' => [
                    'type' => 'object',
                    'properties' => ['key' => ['type' => 'string'], 'value' => ['type' => 'string']],
                    'required' => ['key'],
                ]],
                'required' => ['config'],
            ],
            'array of objects and nested arrays' => [
                'type' => 'object',
                'properties' => ['filters' => [
                    'type' => 'array',
                    'items' => [
                        'type' => 'object',
                        'properties' => [
                            'field' => ['type' => 'string'],
                            'values' => ['type' => 'array', 'items' => ['type' => 'integer']],
                        ],
                        'required' => ['field'],
                    ],
                ]],
            ],
            'unknown type falls back to string' => [
                'type' => 'object',
                'properties' => ['data' => ['type' => 'unknown_type']],
            ],
            'type list falls back to string' => [
                'type' => 'object',
                'properties' => ['maybe' => ['type' => ['string', 'null']]],
            ],
            'missing type is a string' => [
                'type' => 'object',
                'properties' => ['bare' => ['description' => 'No type at all']],
            ],
            'empty properties' => ['type' => 'object', 'properties' => []],
            'missing properties key' => ['type' => 'object'],
            'no input schema at all' => [],
            'empty string description is kept' => [
                'type' => 'object',
                'properties' => ['blank' => ['type' => 'string', 'description' => '']],
            ],
            'enum is ignored outside strings' => [
                'type' => 'object',
                'properties' => [
                    'level' => ['type' => 'integer', 'enum' => [1, 2, 3]],
                    'flag' => ['type' => 'boolean', 'enum' => [true, false]],
                ],
            ],
            'enum with mixed values keeps order' => [
                'type' => 'object',
                'properties' => ['sort' => ['type' => 'string', 'enum' => ['desc', 'asc', 'relevance']]],
            ],
            'description on a nested property' => [
                'type' => 'object',
                'properties' => ['outer' => [
                    'type' => 'object',
                    'properties' => ['inner' => ['type' => 'string', 'description' => 'Nested description']],
                ]],
            ],
            'deeply nested object' => [
                'type' => 'object',
                'properties' => ['l1' => ['type' => 'object', 'properties' => ['l2' => [
                    'type' => 'object',
                    'properties' => ['l3' => ['type' => 'object', 'properties' => ['l4' => ['type' => 'boolean']]]],
                ]]]],
            ],
            'required lists names that do not exist' => [
                'type' => 'object',
                'properties' => ['present' => ['type' => 'string']],
                'required' => ['absent'],
            ],
            'realistic search tool' => [
                'type' => 'object',
                'properties' => [
                    'query' => ['type' => 'string', 'description' => 'Search query (max 400 chars)'],
                    'count' => ['type' => 'integer', 'description' => 'Number of results (1-20)'],
                    'offset' => ['type' => 'integer', 'description' => 'Pagination offset (max 9)'],
                    'freshness' => ['type' => 'string', 'enum' => ['pd', 'pw', 'pm', 'py'], 'description' => 'Time filter'],
                ],
                'required' => ['query'],
            ],
        ];

        $recorded = [];
        foreach ($cases as $name => $inputSchema) {
            $recorded[] = [
                'name' => $name,
                'inputSchema' => $inputSchema,
                'schema' => $factory->object(McpSchemaTranslator::translate($inputSchema, $factory))->toArray(),
            ];
        }
        $names = [
            'property schema is not an object',
            'array items is not an object',
            'description is not a string',
            'enum is not a list',
            'required is not a list',
        ];
        foreach (self::SCHEMA_ERROR_CASES as $index => $inputSchema) {
            try {
                $factory->object(McpSchemaTranslator::translate($inputSchema, $factory))->toArray();
                $this->fail('Case must throw in PHP: '.$index);
            } catch (\Throwable $error) {
                $recorded[] = ['name' => 'throws in PHP: '.$names[$index], 'inputSchema' => $inputSchema, 'error' => true];
            }
        }

        $this->snapshot('schema-translation', [
            'format' => 'opencompany.mcp-schema/v1',
            'cases' => $recorded,
        ]);
    }

    public function test_parameter_vectors(): void
    {
        // The flat parameter shape McpProxyTool::parameters() exposes to the
        // external-tool registry: top-level properties only, `required` as a flag.
        $cases = [
            'top-level properties only' => [
                'type' => 'object',
                'properties' => [
                    'query' => ['type' => 'string', 'description' => 'Search query'],
                    'count' => ['type' => 'integer', 'description' => 'Result count'],
                    'nested' => ['type' => 'object', 'properties' => ['x' => ['type' => 'string']]],
                    'list' => ['type' => 'array', 'items' => ['type' => 'string']],
                ],
                'required' => ['query', 'nested'],
            ],
            'enum and missing type' => [
                'properties' => [
                    'format' => ['enum' => ['json', 'xml']],
                    'bare' => ['description' => 'No type'],
                ],
            ],
            'empty values are dropped like PHP empty()' => [
                'properties' => [
                    'zero_string' => ['type' => 'string', 'description' => '0'],
                    'empty_string' => ['type' => 'string', 'description' => ''],
                    'false' => ['type' => 'boolean', 'description' => false],
                    'zero' => ['type' => 'integer', 'description' => 0],
                    'null' => ['type' => 'string', 'description' => null],
                    'empty_enum' => ['type' => 'string', 'enum' => []],
                    'string_enum' => ['type' => 'string', 'enum' => 'json'],
                    'empty_array' => ['type' => 'string', 'description' => []],
                ],
            ],
            'type list is copied verbatim' => [
                'properties' => ['maybe' => ['type' => ['string', 'null']]],
            ],
            'required not matching any property' => [
                'properties' => ['a' => ['type' => 'string']],
                'required' => ['b'],
            ],
            'no properties' => ['type' => 'object'],
        ];

        $recorded = [];
        foreach ($cases as $name => $inputSchema) {
            $recorded[] = [
                'name' => $name,
                'inputSchema' => $inputSchema,
                'parameters' => $this->parameters($inputSchema),
            ];
        }

        $this->snapshot('parameters', [
            'format' => 'opencompany.mcp-parameters/v1',
            'cases' => $recorded,
        ]);
    }

    public function test_result_normalization_vectors(): void
    {
        $normalizer = new McpResultNormalizer;

        $cases = [
            'single text block' => [
                'content' => [['type' => 'text', 'text' => 'Here are the search results...']],
            ],
            'multiple text blocks are joined with newlines' => [
                'content' => [
                    ['type' => 'text', 'text' => 'Line 1'],
                    ['type' => 'text', 'text' => 'Line 2'],
                    ['type' => 'text', 'text' => 'Line 3'],
                ],
            ],
            'isError is a failure' => [
                'isError' => true,
                'content' => [['type' => 'text', 'text' => 'Rate limit exceeded']],
            ],
            'isError false is a success' => [
                'isError' => false,
                'content' => [['type' => 'text', 'text' => 'ok']],
            ],
            'no content' => [
                'isError' => false,
                'content' => [],
            ],
            'missing content key' => ['isError' => true],
            'non-text blocks are skipped' => [
                'content' => [
                    ['type' => 'image', 'data' => 'aGVsbG8=', 'mimeType' => 'image/png'],
                    ['type' => 'resource_link', 'uri' => 'file:///x', 'name' => 'x'],
                ],
            ],
            'text is extracted in order around other blocks' => [
                'content' => [
                    ['type' => 'text', 'text' => 'before'],
                    ['type' => 'image', 'data' => 'aGVsbG8=', 'mimeType' => 'image/jpeg'],
                    ['type' => 'text', 'text' => 'after'],
                ],
            ],
            'embedded resource is not text' => [
                'content' => [
                    ['type' => 'resource', 'resource' => ['uri' => 'file:///notes', 'text' => 'not a text block']],
                    ['type' => 'text', 'text' => 'summary'],
                ],
            ],
            'structured content is kept in raw and not joined into text' => [
                'content' => [],
                'structuredContent' => ['rows' => [['n' => 1], ['n' => 2]], 'total' => 2],
            ],
            'whitespace and newlines inside text are preserved' => [
                'content' => [
                    ['type' => 'text', 'text' => "  leading\nand trailing  \n"],
                    ['type' => 'text', 'text' => "\n"],
                ],
            ],
            'empty text blocks join into newlines' => [
                'content' => [['type' => 'text', 'text' => ''], ['type' => 'text', 'text' => '']],
            ],
            'unicode text' => [
                'content' => [['type' => 'text', 'text' => "café — naïve ✓ 日本語\n{\"k\":\"v\"}\n\ttab"]],
            ],
            'meta is passed through' => [
                'content' => [['type' => 'text', 'text' => 'done', '_meta' => ['progress' => ['progress' => 1, 'total' => 1]]]],
                '_meta' => ['requestId' => 'req-1'],
            ],
            'empty result' => [],
        ];

        $recorded = [];
        foreach ($cases as $name => $result) {
            $recorded[] = [
                'name' => $name,
                'result' => $result,
                'normalized' => $normalizer->normalize($result),
            ];
        }

        $this->snapshot('result-normalization', [
            'format' => 'opencompany.mcp-result/v1',
            'cases' => $recorded,
        ]);
    }

    public function test_config_import_vectors(): void
    {
        $importer = new McpConfigImporter;

        $cases = [
            'mcpServers with remote and stdio servers' => [
                'mcpServers' => [
                    'linear' => ['type' => 'http', 'url' => 'https://mcp.linear.app/mcp', 'headers' => ['Authorization' => 'Bearer REDACTED']],
                    'filesystem' => ['command' => 'npx', 'args' => ['-y', '@modelcontextprotocol/server-filesystem', '/tmp'], 'env' => ['ROOT' => '/tmp']],
                ],
            ],
            'servers key is used when mcpServers is absent' => [
                'servers' => ['notion' => ['url' => 'https://mcp.notion.com/mcp', 'type' => 'http']],
            ],
            'mcpServers wins over servers' => [
                'mcpServers' => ['a' => ['url' => 'https://a.example/mcp']],
                'servers' => ['b' => ['url' => 'https://b.example/mcp']],
            ],
            'null mcpServers falls through to servers' => [
                'mcpServers' => null,
                'servers' => ['b' => ['url' => 'https://b.example/mcp']],
            ],
            'empty mcpServers does not fall through' => [
                'mcpServers' => [],
                'servers' => ['b' => ['url' => 'https://b.example/mcp']],
            ],
            'no known key' => ['tools' => []],
            'empty document' => [],
            'numeric names' => ['mcpServers' => ['0' => ['url' => 'https://zero.example/mcp'], '1' => ['url' => 'https://one.example/mcp']]],
            'empty name' => ['mcpServers' => ['' => ['url' => 'https://empty.example/mcp']]],
            'server name field wins over the key' => [
                'mcpServers' => ['key-name' => ['name' => 'field-name', 'url' => 'https://x.example/mcp']],
            ],
            'unrelated top-level members are ignored' => [
                'mcpServers' => ['a' => ['url' => 'https://a.example/mcp']],
                'skills' => ['x'],
                'version' => 1,
            ],
            'entry with a non-object value' => ['mcpServers' => ['x' => 'https://x.example/mcp']],
            'entry with a null value' => ['mcpServers' => ['x' => null]],
            'mcpServers is a string' => ['mcpServers' => 'https://x.example/mcp'],
            'mcpServers is a list' => ['mcpServers' => [['url' => 'https://x.example/mcp']]],
        ];

        $recorded = [];
        foreach ($cases as $name => $config) {
            try {
                $recorded[] = ['name' => $name, 'config' => $config, 'servers' => $importer->normalizeServers($config)];
            } catch (\Throwable $error) {
                $recorded[] = ['name' => $name, 'config' => $config, 'error' => true, 'errorClass' => get_class($error)];
            }
        }

        $this->snapshot('config-import', [
            'format' => 'opencompany.mcp-config/v1',
            'cases' => $recorded,
        ]);
    }

    /**
     * The body of McpProxyTool::parameters(), which is private state on the proxy
     * and cannot be built without a saved server record.
     *
     * @param  array<string, mixed>  $inputSchema
     * @return array<string, mixed>
     */
    private function parameters(array $inputSchema): array
    {
        $params = [];
        $properties = $inputSchema['properties'] ?? [];
        $required = $inputSchema['required'] ?? [];

        foreach ($properties as $name => $def) {
            $param = ['type' => $def['type'] ?? 'string'];
            if (in_array($name, $required)) {
                $param['required'] = true;
            }
            if (! empty($def['description'])) {
                $param['description'] = $def['description'];
            }
            if (! empty($def['enum'])) {
                $param['enum'] = $def['enum'];
            }
            $params[$name] = $param;
        }

        return $params;
    }

    /** Verify exact generated bytes and report the first divergent fixture as a PHPUnit diff. */
    private function snapshot(string $name, array $document): void
    {
        $file = base_path("tests/conformance/mcp/{$name}.json");
        $body = json_encode($document, JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES)."\n";
        if (getenv('RECORD_MCP') === '1') {
            $this->assertSame(strlen($body), file_put_contents($file, $body), $name);

            return;
        }

        $this->assertFileExists($file);
        $this->assertSame(file_get_contents($file), $body, $name);
    }
}
