<?php

namespace Tests\Feature\Conformance;

use App\Domain\Vfs\Core\VfsBudget;
use App\Domain\Vfs\Core\VfsCommandExecutor;
use App\Domain\Vfs\Core\VfsCommandSpecRegistry;
use App\Domain\Vfs\Core\VfsEntry;
use App\Domain\Vfs\Core\VfsError;
use App\Domain\Vfs\Core\VfsPageCursor;
use App\Domain\Vfs\Core\VfsReadPage;
use App\Domain\Vfs\Core\VfsShellLexer;
use App\Domain\Vfs\Core\VfsText;
use App\Domain\Vfs\Core\VfsTextPatch;
use App\Domain\Vfs\OpenCompany\Mounts\VfsMountRegistry;
use App\Domain\Vfs\OpenCompany\OpenCompanyVfs;
use App\Domain\Vfs\OpenCompany\Policy\VfsMutationPolicy;
use App\Domain\Vfs\Spec\VfsGuide;
use App\Domain\Vfs\Spec\VfsOperationSpecRegistry;
use App\Domain\Vfs\Spec\VfsSpecDocumentation;
use App\Domain\Vfs\Spec\VfsToolSchemaFactory;
use App\Models\ApprovalRequest;
use App\Models\User;
use Illuminate\Encryption\Encrypter;
use Illuminate\JsonSchema\JsonSchemaTypeFactory;
use Illuminate\Support\Facades\Crypt;
use Illuminate\Support\Str;
use Tests\TestCase;

/**
 * Records the actual PHP executor against a deterministic, database-free facade.
 *
 * The same test checks the recorded outputs by default. Record mode is explicit
 * so running the PHP suite cannot bless changes to the shell contract.
 */
final class VfsShellConformanceTest extends TestCase
{
    private const FORMAT = 'opencompany.vfs-shell/v1';

    private const NOW = '2026-01-03T03:04:05+00:00';

    private const FIXTURE = [
        '/files' => null,
        '/files/.hidden' => "alpha\n",
        '/files/-n' => "literal option\n",
        '/files/a.txt' => "alpha\nbeta\nalpha\nGamma\n",
        '/files/b.txt' => "alpha\nbeta two\nGamma\n",
        '/files/café.txt' => "élan\nécho\n",
        '/files/data.csv' => "name,score,team\nAda,7,red\nBob,2,blue\nCy,7,red\n",
        '/files/empty' => '',
        '/files/gaps.txt' => "alpha\n\n  beta\n\tGamma\n",
        '/files/left.txt' => "a 1\nb 2\nc 3\n",
        '/files/right.txt' => "a red\na blue\nc green\n",
        '/files/sorted-a' => "a\nb\nc\n",
        '/files/sorted-b' => "b\nc\nd\n",
        '/files/obj.json' => '{"name":"Ada","ok":true,"rows":[{"n":2,"key":"b"},{"n":1,"key":"a"},{"n":3,"key":"a"}],"nil":null}',
        '/files/paged.ndjson' => "{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n",
        '/files/space name.txt' => "named\n",
        '/files/sub' => null,
        '/files/sub/deep' => null,
        '/files/sub/deep/a.txt' => "deep alpha\n",
        '/files/sub/note.txt' => "sub alpha\n",
        '/files/tmp' => null,
        '/files/bytes.bin' => ['base64' => 'AN9BQkNERQoA'],
        '/docs' => null,
        '/docs/note' => "alpha\nalpha\nend\n",
        '/records' => null,
        '/records/row.json' => '{"name":"Ada"}',
    ];

    public function test_shell_vectors(): void
    {
        $agent = new User;
        $agent->forceFill(['id' => 'agent-1', 'workspace_id' => 'workspace-1']);
        // Pinned time, runtime budgets, and random bytes make the cases
        // independent of local configuration and reproducible in another runtime.
        $this->travelTo(\Illuminate\Support\Carbon::parse(self::NOW));
        config([
            'vfs.max_exec_output_bytes' => 100_000,
            'vfs.max_content_bytes' => 20 * 1024 * 1024,
        ]);
        $encrypter = Crypt::getFacadeRoot();
        Crypt::swap(new Encrypter(str_repeat('f', 32), 'aes-256-cbc'));
        Str::createRandomStringsUsing(fn (int $length): string => str_repeat('r', $length));
        try {
            foreach (VfsShellCases::groups() as $family => $definitions) {
                $cases = [];
                foreach ($definitions as $name => $input) {
                    $cases[] = $this->runCase($agent, $name, is_string($input) ? ['command' => $input] : $input, $family === 'shell');
                }
                $this->snapshot($family, [
                    'format' => self::FORMAT,
                    'context' => ['agent_id' => $agent->id, 'workspace_id' => $agent->workspace_id, 'now' => self::NOW, 'random_fill' => 'r'],
                    'fixture_fs' => self::FIXTURE,
                    'cases' => $cases,
                ]);
            }
        } finally {
            Str::createRandomStringsNormally();
            Crypt::swap($encrypter);
            $this->travelBack();
        }
    }

    /** Snapshot the shell catalog and the same schema and guides the app exposes. */
    public function test_shell_reference(): void
    {
        $schemas = [];
        $factory = new JsonSchemaTypeFactory;
        foreach (VfsOperationSpecRegistry::all() as $slug => $spec) {
            $schemas[$slug] = [
                'direct' => $spec->direct,
                'description' => $spec->description,
                'schema' => $factory->object(VfsToolSchemaFactory::build($factory, $spec))->toArray(),
            ];
        }
        $this->snapshot('reference', [
            'format' => 'opencompany.vfs-reference/v1',
            'commands' => VfsCommandExecutor::commandCatalog(),
            'tools' => $schemas,
            'guide' => [
                'prompt' => VfsGuide::promptBlock(),
                'readme' => VfsGuide::readme(),
                'examples' => VfsGuide::examples(),
                'reference' => VfsSpecDocumentation::referenceMarkdown('tools'),
            ],
            'code_catalog' => VfsSpecDocumentation::codeCatalog(),
            'openapi' => VfsSpecDocumentation::openApi(),
        ]);
    }

    /** Execute each vector with fresh storage and optional cursor from a prior call. */
    private function runCase(User $agent, string $name, array $input, bool $recordSyntax): array
    {
        $trace = new VfsShellFixtureTrace($input['policy'] ?? 'allow');
        $fs = new VfsShellFixtureFilesystem(array_replace(self::FIXTURE, $input['fixture_fs'] ?? []), $trace);
        $shell = new VfsCommandExecutor($fs, new VfsShellFixturePolicy($trace));
        $cwd = $input['cwd'] ?? '/files';
        $options = $input['budget'] ?? [];
        $cursor = $input['cursor'] ?? null;
        if (isset($input['cursor_from'])) {
            $first = $shell->execute($agent, $input['cursor_from'], $cwd, new VfsBudget(...$options));
            $cursor = $first['next_cursor'];
            $this->assertIsString($cursor, $name.' must produce a continuation cursor');
            $input['cursor'] = $this->decodeCursor($cursor);
        }
        $command = $input['command'];
        try {
            $run = $shell->execute($agent, $command, $cwd, new VfsBudget(...$options), cursor: $cursor);
            if ($run['next_cursor'] !== null) {
                $run['next_cursor'] = $this->decodeCursor($run['next_cursor']);
            }
            $run['final_cwd'] = $run['cwd'];
            unset($run['cwd']);
            // A piped listing can print a cursor owned by a later command.
            // Replace only authenticated fixtures, preserving surrounding bytes.
            $run['stdout'] = $this->normalizeEmbeddedCursors($run['stdout']);
            $run['stderr'] = $this->normalizeEmbeddedCursors($run['stderr']);
        } catch (VfsError $error) {
            $context = array_diff_key($error->context, array_flip(['stdout', 'stderr', 'exit_code']));
            if (isset($context['next_cursor'])) {
                $context['next_cursor'] = $this->decodeCursor($context['next_cursor']);
            }
            $run = [
                'ok' => false,
                'stdout' => $this->normalizeEmbeddedCursors($error->context['stdout'] ?? ''),
                'stderr' => $this->normalizeEmbeddedCursors($error->context['stderr'] ?? $error->getMessage()),
                'exit_code' => $error->context['exit_code'] ?? ($error->errorCode === 'approval_required' ? null : 2),
                'error' => [
                    'code' => $error->errorCode,
                    'message' => $error->getMessage(),
                    'context' => $context,
                ],
            ];
        }

        $syntax = [];
        if ($recordSyntax) {
            try {
                $syntax = ['syntax' => VfsShellLexer::parse($command)];
            } catch (VfsError $error) {
                $syntax = ['syntax_error' => ['code' => $error->errorCode, 'message' => $error->getMessage(), 'context' => $error->context]];
            }
        }

        return ['name' => $name, 'cwd' => $cwd, ...$input, ...$syntax, 'effect' => $shell->classifyEffect($command), ...$run, 'events' => $trace->events];
    }

    /** The fixture scope is a public hash of the fixed workspace and actor IDs. */
    private function decodeCursor(string $token): array
    {
        return json_decode(Crypt::decryptString($token), true, flags: JSON_THROW_ON_ERROR);
    }

    /** Remove randomized ciphertext only where the executor embeds a cursor in display text. */
    private function normalizeEmbeddedCursors(string $output): string
    {
        return preg_replace_callback('/pass cursor "([A-Za-z0-9+\/=]+)"/', function (array $match): string {
            return 'pass cursor '.json_encode($this->decodeCursor($match[1]), JSON_THROW_ON_ERROR | JSON_UNESCAPED_SLASHES);
        }, $output) ?? $output;
    }

    /** Verify exact generated bytes and report the first divergent fixture as a PHPUnit diff. */
    private function snapshot(string $name, array $document): void
    {
        $file = base_path("tests/conformance/vfs-shell/{$name}.json");
        // A Rust exception annotates the PHP baseline. Preserve validated
        // annotations on record and verify them independently of PHP output.
        if (isset($document['cases']) && is_file($file)) {
            $stored = json_decode(file_get_contents($file), true, flags: JSON_THROW_ON_ERROR);
            $fixes = [];
            foreach ($stored['cases'] as $case) {
                if (! array_key_exists('expected_fix', $case)) {
                    continue;
                }
                $fix = $case['expected_fix'];
                $this->assertIsArray($fix);
                $this->assertIsString($fix['reason'] ?? null);
                $this->assertNotSame('', trim($fix['reason']));
                $this->assertIsArray($fix['expected'] ?? null);
                $this->assertNotEmpty($fix['expected']);
                $this->assertSame([], array_diff(array_keys($fix['expected']), [
                    'stdout', 'stderr', 'exit_code', 'final_cwd', 'ok', 'class',
                    'truncated', 'output_truncated', 'next_cursor', 'result', 'events',
                    'error', 'syntax', 'syntax_error', 'effect',
                ]));
                $fixes[$case['name']] = $fix;
            }
            foreach ($document['cases'] as &$case) {
                if (isset($fixes[$case['name']])) {
                    $case['expected_fix'] = $fixes[$case['name']];
                    unset($fixes[$case['name']]);
                }
            }
            unset($case);
            $this->assertSame([], $fixes, "Fix annotations reference removed vectors");
        }
        $body = json_encode($document, JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES)."\n";
        if (getenv('RECORD_VFS_SHELL') === '1') {
            $this->assertSame(strlen($body), file_put_contents($file, $body), $name);

            return;
        }

        $this->assertFileExists($file);
        $this->assertSame(file_get_contents($file), $body, $name);
    }
}

/** Ordered calls that cross the filesystem or write authorization boundary. */
final class VfsShellFixtureTrace
{
    public array $events = [];

    public function __construct(public readonly string $policy) {}
}

/** Makes policy outcomes explicit inputs while recording the shell's exact request. */
final class VfsShellFixturePolicy extends VfsMutationPolicy
{
    public function __construct(private readonly VfsShellFixtureTrace $trace) {}

    public function assertAllowedOrRequestApproval(
        User $agent,
        string $directToolSlug,
        string $operation,
        string $subject,
        array $requiredTools,
        array $parameters = [],
        ?string $channelId = null,
        string $hint = '',
        ?array $preview = null,
        ?string $actionClass = null,
    ): ?ApprovalRequest {
        $this->trace->events[] = [
            'operation' => 'authorize',
            'tool' => $directToolSlug,
            'action' => $operation,
            'subject' => $subject,
            'required_tools' => $requiredTools,
            'action_class' => $actionClass,
        ];

        return match ($this->trace->policy) {
            'deny' => throw VfsError::permissionDenied($subject, 'fixture policy denied this operation'),
            'approval' => throw VfsError::approvalRequired('Fixture approval required.', ['approval_id' => 'approval-1']),
            'allow' => null,
            default => throw new \LogicException('Unrecognized fixture policy'),
        };
    }
}

/**
 * Test-only storage. Null values denote directories, strings denote UTF-8 bytes
 * and base64 objects denote binary bytes. The parent still owns ordinary paging,
 * budget-aware content reads and path normalization.
 */
final class VfsShellFixtureFilesystem extends OpenCompanyVfs
{
    private array $nodes = ['/' => null];

    public function __construct(array $nodes, private readonly VfsShellFixtureTrace $trace)
    {
        foreach ($nodes as $path => $node) {
            $this->nodes[$path] = is_array($node) ? base64_decode($node['base64'], true) : $node;
        }
    }

    public function assertBoundWorkspace(User $agent): void
    {
        if ($agent->workspace_id !== 'workspace-1' || $agent->id !== 'agent-1') {
            throw VfsError::workspaceBindingMismatch();
        }
    }

    public function mounts(): VfsMountRegistry
    {
        return new VfsMountRegistry;
    }

    public function list(User $agent, string $path, ?VfsBudget $budget = null): array
    {
        $this->requireNode($path);
        if ($this->nodes[$path] !== null) {
            throw VfsError::notReadable($path);
        }
        $entries = [];
        foreach ($this->nodes as $name => $node) {
            if ($name !== $path && dirname($name) === $path) {
                $entries[$name] = $this->entry($name);
            }
        }
        ksort($entries, SORT_STRING);

        return array_slice(array_values($entries), 0, ($budget ?? new VfsBudget)->maxEntries);
    }

    public function stat(User $agent, string $path): array
    {
        return $this->entry($path)->jsonSerialize();
    }

    public function read(User $agent, string $path, ?VfsBudget $budget = null): string
    {
        $this->requireNode($path);
        $budget ??= new VfsBudget;
        $content = $this->nodes[$path];
        if ($content === null) {
            if ($budget->isContentRead()) {
                throw VfsError::notReadable($path);
            }

            return implode("\n", array_map(fn (VfsEntry $entry): string => $entry->name, $this->list($agent, $path, $budget)))."\n";
        }
        $budget->recordReadVersion($this->version($path));
        $budget->recordCanonicalPath($path);

        return VfsText::fit($content, $budget, $path);
    }

    /** A generated file yields whole NDJSON records and uses the real cursor codec. */
    public function readPage(User $agent, string $path, ?VfsBudget $budget = null, ?string $cursor = null): VfsReadPage
    {
        if ($path !== '/files/paged.ndjson') {
            return parent::readPage($agent, $path, $budget, $cursor);
        }
        $budget ??= new VfsBudget;
        $adapter = 'fixture-ndjson-v1';
        $scope = VfsPageCursor::agentScope($agent);
        $decoded = VfsPageCursor::decode($cursor, $path, $adapter, $scope);
        $offset = $decoded['state']['offset'] ?? 0;
        if (! is_int($offset) || $offset < 0) {
            throw VfsError::invalid('Invalid fixture record offset.');
        }
        $records = explode("\n", rtrim($this->nodes[$path], "\n"));
        $chunk = array_slice($records, $offset, $budget->maxEntries);
        $count = count($chunk);
        $end = $offset + $count;
        $more = $end < count($records);
        $next = $more ? VfsPageCursor::encode($path, $adapter, $scope, ['offset' => $end], $decoded['seen'] + $count) : null;

        return new VfsReadPage($chunk === [] ? '' : implode("\n", $chunk)."\n", $more, $next, $decoded['seen'], $count, $count, 0);
    }

    /** This fixture models a mount with no content index. */
    public function searchWithMetadata(User $agent, string $pattern, array $paths, ?VfsBudget $budget = null, bool $regex = false, bool $caseInsensitive = false): array
    {
        return ['matches' => []];
    }

    public function write(
        User $agent,
        string $path,
        string $content,
        string $mode = 'create',
        ?string $version = null,
        ?array $toolParameters = null,
        bool $permissionAlreadyChecked = false,
    ): array {
        $this->checkParent($path);
        $this->checkVersion($path, $version);
        if ($mode === 'create' && array_key_exists($path, $this->nodes)) {
            throw VfsError::invalid("Path already exists: {$path}");
        }
        $this->nodes[$path] = $content;
        $this->trace->events[] = [
            'operation' => 'write', 'path' => $path, 'mode' => $mode, 'version' => $version,
            'permission_already_checked' => $permissionAlreadyChecked, 'content' => $this->encodeWrite($path, $content),
        ];

        return ['status' => 'written', 'path' => $path];
    }

    public function patch(User $agent, string $path, string $patch, ?string $version = null, ?array $toolParameters = null): array
    {
        $this->requireNode($path);
        $this->checkVersion($path, $version);
        $this->nodes[$path] = VfsTextPatch::parse($patch)->apply($this->nodes[$path], $path)['content'];
        $this->trace->events[] = ['operation' => 'patch', 'path' => $path, 'patch' => $patch, 'version' => $version];

        return ['status' => 'updated', 'path' => $path];
    }

    public function makeDirectory(User $agent, string $path, ?array $toolParameters = null): array
    {
        // The facade's file mount creates missing parents. The shell checks
        // for an existing parent itself when -p was not supplied.
        $missing = [];
        for ($parent = $path; ! array_key_exists($parent, $this->nodes); $parent = dirname($parent)) {
            $missing[] = $parent;
        }
        if ($this->nodes[$parent] !== null) {
            throw VfsError::notWritable($path);
        }
        foreach (array_reverse($missing) as $directory) {
            $this->nodes[$directory] = null;
        }
        $this->trace->events[] = ['operation' => 'mkdir', 'path' => $path];

        return ['status' => 'created', 'path' => $path];
    }

    public function touch(User $agent, string $path): array
    {
        $this->checkParent($path);
        $status = array_key_exists($path, $this->nodes) ? 'touched' : 'created';
        if ($status === 'created') {
            $this->nodes[$path] = '';
        }
        $this->trace->events[] = ['operation' => 'touch', 'path' => $path];

        return ['status' => $status, 'path' => $path];
    }

    public function copy(User $agent, string $source, string $destination): array
    {
        $this->requireNode($source);
        $this->checkParent($destination);
        $this->nodes[$destination] = $this->nodes[$source];
        $this->trace->events[] = ['operation' => 'copy', 'source' => $source, 'destination' => $destination];

        return ['status' => 'copied', 'path' => $destination];
    }

    public function move(User $agent, string $source, string $destination, ?array $toolParameters = null): array
    {
        $this->requireNode($source);
        $this->checkParent($destination);
        foreach ($this->subtree($source) as $path) {
            $this->nodes[$destination.substr($path, strlen($source))] = $this->nodes[$path];
            unset($this->nodes[$path]);
        }
        $this->trace->events[] = ['operation' => 'move', 'source' => $source, 'destination' => $destination];

        return ['status' => 'moved', 'path' => $destination];
    }

    public function remove(User $agent, string $path, ?array $toolParameters = null): array
    {
        $this->requireNode($path);
        foreach ($this->subtree($path) as $node) {
            unset($this->nodes[$node]);
        }
        $this->trace->events[] = ['operation' => 'remove', 'path' => $path];

        return ['status' => 'deleted', 'path' => $path];
    }

    public function truncate(User $agent, string $path): array
    {
        $this->requireNode($path);
        $this->nodes[$path] = '';
        $this->trace->events[] = ['operation' => 'truncate', 'path' => $path];

        return ['status' => 'updated', 'path' => $path];
    }

    /** Stable metadata for list, find, stat and the binary inspection commands. */
    private function entry(string $path): VfsEntry
    {
        $this->requireNode($path);
        $content = $this->nodes[$path];
        $mime = match (pathinfo($path, PATHINFO_EXTENSION)) {
            'bin' => 'application/octet-stream',
            'json' => 'application/json',
            'csv' => 'text/csv',
            'ndjson' => 'application/x-ndjson',
            default => 'text/plain',
        };

        return new VfsEntry(
            $path === '/' ? '/' : basename($path),
            $path,
            $content === null ? 'directory' : 'file',
            canonicalPath: $path,
            version: $this->version($path),
            capabilities: $content === null ? ['browse', 'read'] : ['read', 'write'],
            metadata: $content === null ? [] : ['size' => strlen($content), 'mime_type' => $mime, 'updated_at' => '2026-01-02T03:04:05+00:00'],
        );
    }

    private function version(string $path): ?string
    {
        $content = $this->nodes[$path] ?? null;

        return $content === null ? null : hash('sha256', $content);
    }

    private function requireNode(string $path): void
    {
        if (! array_key_exists($path, $this->nodes)) {
            throw VfsError::notFound($path);
        }
    }

    private function checkParent(string $path): void
    {
        $parent = dirname($path);
        $this->requireNode($parent);
        if ($this->nodes[$parent] !== null) {
            throw VfsError::notWritable($path);
        }
    }

    private function checkVersion(string $path, ?string $given): void
    {
        $current = $this->version($path);
        if ($given !== null && $given !== $current) {
            throw VfsError::conflict($path, $current, $given);
        }
    }

    private function subtree(string $root): array
    {
        return array_values(array_filter(array_keys($this->nodes), fn (string $node): bool => $node === $root || str_starts_with($node, $root.'/')));
    }

    /**
     * Archive writers embed the system clock. These writes are verified by
     * reading the archive back in the same vector; the trace still checks order.
     */
    private function encodeWrite(string $path, string $content): string|array
    {
        if (in_array($path, ['/files/fixture.tar', '/files/fixture.tgz', '/files/fixture.zip'], true)) {
            return ['archive' => pathinfo($path, PATHINFO_EXTENSION)];
        }

        return mb_check_encoding($content, 'UTF-8') && ! str_contains($content, "\0")
            ? $content
            : ['base64' => base64_encode($content)];
    }
}

/** Independently named shell inputs, grouped by the contract they exercise. */
final class VfsShellCases
{
    /** @return array<string, array<string, string|array>> */
    public static function groups(): array
    {
        return [
            'shell' => self::lines(<<<'CASES'
empty command ::
whitespace and empty separators :: ; ; true ;; false
word concatenation :: printf '<%s>\n' a" b"' c' "" ''
escaped whitespace and operators :: echo a\ b a\|b a\;b a\&b
single quote preserves backslashes :: printf '%s\n' 'back\slash'
double quote backslash rules :: printf '%s\n' "d\q" "d\"q" "d\\q" "\$?"
option-like quoted operand :: cat "-n"
escaped leading dash :: cat \-n
option terminator :: cat -- -n
glob files :: cat ?.txt
glob bracket classes :: cat [ab].txt
glob across directories :: cat */deep/a.txt
glob unmatched preserves operand :: cat zz*.txt
glob quoted is literal :: cat '*.txt'
glob escaped is literal :: cat \*.txt
glob partially quoted :: cat "a"*.txt
glob hidden explicit :: cat .*
glob brace syntax :: cat {a,b}.txt
glob expansion is operand-specific :: echo *.txt
lexical hard error unmatched quote :: echo 'unclosed
lexical hard error incomplete pipe :: echo hi |
lexical hard error leading pipe :: | echo hi
lexical hard error dangling conditional :: echo hi &&
lexical hard error empty pipe command :: echo hi | | wc
lexical hard error dangling redirect :: echo hi >
lexical command substitution rejected :: echo $(pwd)
lexical subshell rejected :: (pwd)
lexical environment assignment rejected :: FOO=bar echo value
lexical ordinary variable :: echo $HOME
lexical braced variable :: echo "${HOME}"
lexical tilde :: echo ~
lexical comment handling :: echo hi # comment
lexical background operator :: echo hi &
lexical control flow keyword :: while
lexical brace grouping :: { echo hi; }
lexical extended test grouping :: [[ a = a ]]
lexical process substitution :: cat <(echo hi)
lexical closing a descriptor :: echo hi >&-
lexical input descriptor duplication :: cat <&1
lexical descriptor to unsupported target :: echo hi >&0
lexical no command :: > tmp/out
lexical double quote unterminated :: echo "open
lexical trailing backslash :: echo hi \
status negation :: ! false && echo passed
status negation and pipeline :: echo alpha | ! grep -q beta && echo passed
stdout clobber spelling :: echo hi >|tmp/out; cat tmp/out
stdout merge shorthand :: echo hi >&tmp/out; cat tmp/out
two here strings :: cat <<< first <<< second
conditional conjunction skip :: false && echo no; echo yes
conditional disjunction skip :: true || echo no; echo yes
conditional chain equal precedence :: true || false && echo yes
error caught by disjunction :: cat missing || echo recovered:$?
error ends line :: echo before; cat missing
success following error :: cat missing; printf 'status=%s\n' $?
pipeline earlier failure :: cat missing | wc -l
pipeline final failure :: echo hi | cat missing
pipeline does not use pipefail :: false | true && echo yes
status expansion in double quote :: false; echo "[$?]"
status expansion shielded :: false; echo '$?' \$?
cwd persists across groups :: cd sub; pwd; cat note.txt
cwd changes in pipeline :: cd sub | pwd; pwd
stdin file redirect replaces pipe :: echo ignored | cat < a.txt
stdin redirect null :: cat < /dev/null
stdout null :: echo ignore >/dev/null; echo displayed
stdout output order :: echo one > tmp/first > tmp/second; wc -c tmp/first tmp/second
stdout append :: echo one > tmp/a; echo two >> tmp/a; cat tmp/a
stderr redirect captures error :: cat missing 2> tmp/err; cat tmp/err
stderr redirect append :: echo before > tmp/err; cat missing 2>> tmp/err; cat tmp/err
stderr redirected failure still sets status :: cat missing 2>/dev/null || echo recovered:$?
stderr merge pipe :: cat missing 2>&1 | wc -l
stderr merge shorthand :: cat missing |& wc -l
stderr merge follows file :: cat missing >tmp/both 2>&1; cat tmp/both
stderr merge snapshots original stdout :: cat missing 2>&1 >tmp/out
stdout merge to stderr :: echo hi 1>&2
both streams redirected :: cat missing &> tmp/both; cat tmp/both
both streams appended :: echo first > tmp/out; cat missing &>> tmp/out; cat tmp/out
here string :: cat <<< 'a b'
here string empty :: wc -c <<< ''
preflight unsupported in skipped branch :: true || curl example.invalid
preflight bad flag prevents an earlier mutation :: touch tmp/never; false && ls --bogus
preflight bad inner command :: echo hello | xargs sh
preflight unknown command :: made_up_command
preflight malformed env :: env PWD=x
preflight command only discovery :: command echo a
preflight bad descriptor :: echo hi 3> tmp/unknown
preflight invalid script does not preflight program :: echo before; false && sed '!' a.txt
CASES
            ) + [
                'backtick rejected' => 'echo `pwd`',
                'backtick inside double quote rejected' => 'echo "`pwd`"',
                'multiple heredocs on one pipeline' => "cat <<ONE | cat <<TWO\nfrom one\nONE\nfrom two\nTWO",
                'heredoc on earlier list group' => "cat <<ONE; echo last\nbody\nONE",
                'newline versus pipe continuation' => "echo first\nprintf '%s\\n' second |\ncat",
                'backslash newline is removed' => "echo one\\\ntwo",
                'heredoc detached body' => "cat <<EOF\nalpha\nbeta\nEOF\necho end",
                'heredoc quoted delimiter' => "cat <<'EOF'\n\$PRESERVED\nEOF",
                'heredoc strips tabs only' => "cat <<-EOF\n\tone\n  two\n\tEOF",
                'heredoc terminator is exact' => "cat <<EOF\nEOF \nEOF",
                'heredoc missing terminator' => "cat <<EOF\nline",
                'declared delete wins line classification' => 'echo hi > tmp/out; false && rm a.txt',
                'policy denial is handled like a command error' => ['command' => 'echo prefix; touch tmp/out || echo fallback', 'policy' => 'deny'],
                'approval stops disjunction and remaining commands' => ['command' => 'echo prefix; touch tmp/out || echo denied; echo suffix', 'policy' => 'approval'],
                'truncated glob write refused before authorization' => ['command' => 'rm *.generated', 'fixture_fs' => array_fill_keys(array_map(fn ($n) => "/files/{$n}.generated", range(1, 150)), '')],
            ],
            'browse' => self::lines(<<<'CASES'
pwd physical :: pwd -P
pwd logical :: pwd -L
cd default :: cd; pwd
cd fails on file :: cd a.txt
cd fails on absent directory :: cd missing
ls default cwd :: ls
ls literal names :: ls -1F .
ls includes dot entries :: ls -a
ls includes hidden only :: ls -A
ls long with human sizes :: ls -lhS
ls time order reversed :: ls -ltr
ls operand directories not opened :: ls -d . sub
ls recursive :: ls -R sub
ls multiple directories and files :: ls a.txt sub tmp
dir alias :: dir sub
ll alias :: ll sub
tree directories only :: tree -d --level 2
tree all and ignored names :: tree -a -L 1 -I 'a*'
tree pattern :: tree -P '*.txt' sub
find name and type :: find . -name 'a*' -type f -print
find case-insensitive name :: find . -iname 'GAPS.TXT'
find path and ipath :: find . -path '*/sub/*' -a -ipath '*/DEEP/*'
find depth and empty :: find . -maxdepth 1 -mindepth 1 -empty
find long depth :: find sub --max-depth 1
find explicit or :: find . \( -name 'a.txt' -o -name 'b.txt' \) -ls
find aliases and negation :: find . -mindepth 1 -maxDepth 1 \( -not -type f -or ! -name '*.txt' \) -and -print
find age and bytes :: find . -mtime 1 -mmin +10 -size +4c
find binary output :: find sub -type f -print0
find null-delimited input :: find sub -type f -print0 | xargs -0 -n1 basename
find mutating predicate rejected :: find . -delete
stat JSON :: stat a.txt
stat short format :: stat -c '%n %s %F %y %i %% %Q' a.txt sub
stat filesystem format alias :: stat -f '%n' a.txt
stat long format :: stat --format='%n' a.txt
file type :: file a.txt obj.json bytes.bin
file mime brief :: file -bi a.txt bytes.bin
file mime long :: file --brief --mime obj.json
realpath missing allowed :: realpath -m ./missing ../files////sub
realpath existing required :: realpath -e a.txt
readlink flags :: readlink -femn a.txt
dirname root :: dirname /
dirname relative :: dirname a/b/
basename suffix :: basename /files/a.txt .txt
which lists supported commands :: which cat ll
which unsupported command :: which curl
which unknown command :: which missing
type alias :: type egrep
help list :: help
help command :: help grep
help on unsupported command :: bash --help
help unknown :: help nonexistent
man alias help :: man ll
command discovery :: command -v cat
env filtered values :: env PWD
printenv stable metadata :: printenv
printenv absent variable :: printenv HOME
date ISO :: date -uI
date RFC :: date -R -d '2020-02-29 01:02:03 +02:00'
date components :: date -u -d '2020-02-29 01:02:03 +02:00' '+%Y %m %d %H %M %S %F %T %s %a %b %Z %z %j %u %% %Q'
date invalid :: date -d not-a-time
test implicit nonempty :: test abc
test string comparisons :: test \( a = a -a a == a \) -o a != a
test integer comparisons :: [ 2 -eq 2 -a 1 -ne 2 -a 1 -lt 2 -a 2 -le 2 -a 3 -gt 2 -a 2 -ge 2 ]
test path predicates :: test -e a.txt -a -f a.txt -a -d sub -a -s a.txt
test string predicates :: test -z '' -a ! -n ''
test missing path :: test -d missing
test invalid integer :: test two -lt 4
test unmatched bracket :: [ a = a
CASES
            ),
            'read-search' => self::lines(<<<'CASES'
cat raw :: cat a.txt
cat numbered :: cat -n a.txt
cat long numbered :: cat --number gaps.txt
cat inserts newline between operands :: cat obj.json a.txt
cat explicit stdin :: echo stream | cat - a.txt
less alias :: less a.txt
more alias :: more a.txt
head by lines :: head -n2 a.txt b.txt
head shorthand :: head -2 a.txt
head shorthand unit :: head -4c a.txt
head by bytes :: head -c 4 café.txt
head long by lines :: head --lines=2 a.txt
head long by bytes :: head --bytes 4 a.txt
head zero :: head -n0 a.txt
head invalid size :: head -n nope a.txt
tail by lines :: tail -n2 a.txt b.txt
tail by bytes :: tail -c4 a.txt
tail quiet :: tail -q -1 a.txt b.txt
tail verbose :: tail -v -1 a.txt
tail long by lines :: tail --lines=2 b.txt
tail long by bytes :: tail --bytes 3 b.txt
tail unsupported follow :: tail -f a.txt
wc default :: wc a.txt b.txt
wc all counts :: wc -l -w -c -m -L café.txt
wc long :: wc --lines --words --bytes --chars café.txt
du default :: du .
du flags :: du -hac --max-depth=1 .
du summary :: du -s -d 0 .
grep default literal :: grep 'alp.a' a.txt
grep recursive include exclude :: grep -r --include '*.txt' --exclude 'note.txt' --max-depth 2 alpha .
grep recursive uppercase :: grep -R alpha sub
grep regex contexts and max count :: grep -nE -A1 -B1 -m2 '^alpha$' a.txt
grep combined context :: grep -C1 beta a.txt
grep ignore case and basename :: grep -iH gamma a.txt
grep only matching :: grep -oh '[a-z]+' a.txt
grep regex empty match :: grep -Eo 'a*' a.txt
grep no filename :: grep -h alpha a.txt b.txt
grep file counts :: grep -c alpha a.txt b.txt
grep matching paths :: grep -l alpha a.txt empty
grep nonmatching paths :: grep -L alpha a.txt empty
grep only text :: grep -I ABC bytes.bin a.txt
grep fixed invert :: grep -Fv alpha a.txt
grep entire line :: grep -x beta a.txt
grep whole word :: grep -w alpha sub/note.txt
grep quiet short circuit :: grep -q alpha a.txt missing && echo yes
grep silent missing :: grep -s alpha missing a.txt
grep multiple expressions :: grep -e beta -e Gamma a.txt
grep invalid regex :: grep -E '[' a.txt
egrep alias :: egrep 'alp.a' a.txt
fgrep alias :: fgrep 'alp.a' a.txt
search alias :: search alpha a.txt
rg default regex :: rg '^alp.a$' a.txt
rg files (hidden, glob, type) :: rg --files --hidden -g '*.txt' --glob '!b.txt' -t txt --type=txt .
rg ignore case and line numbers :: rg -in gamma a.txt
rg invert count :: rg -vc alpha a.txt
rg only matched path :: rg -l alpha a.txt empty
rg whole word and line :: rg -wx alpha a.txt
rg fixed only match plus labels :: rg -FoH alpha a.txt
rg no labels :: rg -h alpha a.txt b.txt
rg suppress missing errors :: rg -s alpha missing a.txt
rg quiet max count :: rg -q -m1 alpha a.txt
rg pattern and contexts :: rg -e beta -A1 -B1 -C1 --max-depth 1 .
rg recursive compatibility flag :: rg -rn alpha sub
rg recursive compatibility uppercase :: rg -R alpha
rg ambiguous replacement :: rg -r replacement alpha a.txt
CASES
            ),
            'text' => self::lines(<<<'CASES'
echo flags :: echo -e 'one\n\ttwo'; echo -n three; echo -E '\n'
sort default :: sort a.txt
sort keys and separators :: sort -t, -k2,2nr data.csv
sort reverse numeric unique :: printf '01\n1\n3\n-1\n' | sort -rnu
sort ignore case stable :: printf 'Z\nz\nA\n' | sort -fs
sort human :: printf '1K\n900\n2M\n' | sort -h
sort natural version :: printf 'v10\nv2\nv1\n' | sort -V
sort month and blanks :: printf ' Feb\njan\n???\n' | sort -Mb
uniq counts :: sort a.txt | uniq -c
uniq duplicates :: sort a.txt | uniq -d
uniq unique :: sort a.txt | uniq -u
uniq compare fields and chars :: printf '1 abc\n2 ABC\n3 abd\n' | uniq -if1 -s1 -w1
cut fields and delimiter :: cut -d, -f1,3 --output-delimiter=':' -s data.csv
cut complement :: cut --complement -d, -f2 data.csv
cut char range :: cut -c2-4 a.txt
cut byte open ranges :: cut -b-2,4- a.txt
cut malformed range :: cut -f5-2 a.txt
tr translate range :: tr a-z A-Z a.txt
tr delete :: tr -d '[:space:]' a.txt
tr squeeze :: printf 'abbccc\n' | tr -s bc
tr complement short :: tr -cd '[a-z]\n' a.txt
tr complement uppercase :: tr -Cd '[a-z]\n' a.txt
nl empty lines :: nl -b a -v 3 -i 2 -w 2 -s ':' gaps.txt
nl default :: nl gaps.txt
rev code points :: rev café.txt
tac final newline :: tac a.txt
tac missing newline :: tac obj.json
paste ordinary :: paste -d ',:' a.txt b.txt gaps.txt
paste serial :: paste -s -d ',' a.txt b.txt
paste stdin operand :: printf 'left\n' | paste - a.txt
seq default :: seq 3
seq equal widths :: seq -w -s, 8 11
seq formatted :: seq -f '%.2f' 0.25 0.25 0.75
seq descending :: seq 3 '-1' 1
seq invalid step :: seq 1 0 3
seq output bound :: seq 10001
base64 default :: base64 bytes.bin
base64 control wrap :: base64 -w4 a.txt
base64 decode :: base64 -d <<< '4oKsCg=='
base64 decode uppercase :: base64 -D <<< 'YWJj'
base64 decode invalid :: base64 --decode <<< '???'
column custom separators :: column -t -s, -o '::' data.csv
fold wrap by words :: fold -s -w6 b.txt
fmt paragraph :: fmt -w12 gaps.txt
expand initial tabs :: printf '\ta\tb\n' | expand -i -t4
expand tabs :: printf '\ta\tb\n' | expand -t4
unexpand initial spaces :: printf '    a    b\n' | unexpand -t4
unexpand all spaces :: printf '    a    b\n' | unexpand -a -t4
tsort topology :: printf 'b c\na b\na d\n' | tsort
tsort cycle :: printf 'a b\nb a\n' | tsort
look prefix :: look -f a a.txt
join fields :: join -1 1 -2 1 left.txt right.txt
join delimiter :: join -t ' ' -j 1 left.txt right.txt
shuf line count with one input :: shuf -en1 one
shuf replacement from one input :: shuf -ern3 one
shuf null output to pipe :: shuf -ez one | xxd -p
bc literals and precedence :: bc -lq <<< '2 + 3 * (4 - 1)'
bc division by zero :: bc <<< '2 / 0'
expr arithmetic :: expr 7 + 4 \* 2
expr zero is false :: expr 2 - 2
xargs batching :: printf 'one\ntwo\nthree\n' | xargs -n2 echo
xargs no input :: printf '' | xargs -r echo not-run
xargs custom separator and replacement :: printf 'a,b' | xargs -d, -I '{}' printf '<%s>\n' '{}'
xargs passes literals :: printf '%s\n' -n '*.txt' | xargs -n1 echo
xargs nested policy :: printf 'a.txt\n' | xargs -n1 xargs sed -i 's/a/A/g'
xargs without a command :: printf 'one\ntwo\n' | xargs
CASES
            ),
            'compare' => self::lines(<<<'CASES'
cmp identical :: cmp a.txt a.txt
cmp short differences :: cmp a.txt b.txt
cmp quiet :: cmp -s a.txt b.txt
cmp octal byte listing :: cmp -l -n10 a.txt b.txt
cmp printable bytes :: cmp -b a.txt b.txt
cmp skip both inputs :: cmp -i 6:6 -n4 a.txt b.txt
cmp stdin :: cat a.txt | cmp - a.txt
comm default :: comm sorted-a sorted-b
comm only common :: comm -12 sorted-a sorted-b
comm only first :: comm -23 sorted-a sorted-b
comm only second :: comm -13 sorted-a sorted-b
comm verifies input order :: comm --check-order a.txt sorted-a
comm allows unsorted input :: comm --nocheck-order a.txt sorted-a
md5 alias :: md5 a.txt
md5sum file :: md5sum a.txt
sha1 file :: sha1sum a.txt
sha256 file :: sha256sum a.txt
checksum alias :: checksum a.txt
verify md5 :: md5sum a.txt | md5sum -c
verify sha1 :: sha1sum a.txt | sha1sum -c
verify sha256 :: sha256sum a.txt | sha256sum -c
checksum mismatch :: printf '00000000000000000000000000000000  a.txt\n' | md5sum -c
CASES
            ),
            'binary-archive' => self::lines(<<<'CASES'
xxd hex view :: xxd -u -c8 -g2 -l7 bytes.bin
xxd plain and offset :: xxd -ps2 bytes.bin
xxd reverse plain :: xxd -rp <<< '6162630a'
xxd reverse unsupported format :: xxd -r <<< '6162'
strings minimum bytes :: strings -n 3 bytes.bin
iconv UTF-8 output :: iconv -f ISO-8859-1 -t UTF-8 bytes.bin | xxd -p
iconv discard invalid bytes :: iconv -c -f UTF-8 -t ASCII bytes.bin | xxd -p
gzip binary output refused :: gzip a.txt
gzip round trip :: gzip -c1 a.txt > tmp/a.gz; gzip -d tmp/a.gz
gzip gunzip flags :: gzip -9 a.txt > tmp/a.gz; gunzip -ct tmp/a.gz
zcat stdin :: gzip a.txt | zcat
zgrep modes :: gzip a.txt > tmp/a.gz; zgrep -niEHo -m2 -A1 -B1 -C1 -e 'alp.a' tmp/a.gz
zgrep counts and invert :: gzip a.txt | zgrep -cvF alpha
zgrep file and line :: gzip a.txt > tmp/a.gz; zgrep -lx alpha tmp/a.gz
zgrep quiet and without filename :: gzip a.txt | zgrep -qhw alpha
tar list and extraction :: tar -cvf fixture.tar -C /files --exclude '*.csv' sub; tar -tvf fixture.tar; tar -xf fixture.tar -C tmp --strip-components=1; cat tmp/note.txt
tar gzip archive :: tar -czf fixture.tgz a.txt; tar -tzf fixture.tgz
tar stdout and stderr :: tar -cvf - a.txt | tar -tf -
tar invalid input :: tar -tf a.txt
zip round trip :: zip -rjq fixture.zip sub; unzip -l fixture.zip; unzip -t fixture.zip; unzip -p fixture.zip
unzip extraction flags :: zip -q fixture.zip a.txt; unzip -oq -d tmp fixture.zip; cat tmp/a.txt
unzip creation is required :: unzip -l a.txt
CASES
            ) + array_combine(
                array_map(fn (int $level): string => "gzip level {$level}", range(2, 8)),
                array_map(fn (int $level): string => "gzip -{$level} a.txt | gunzip", range(2, 8)),
            ),
            'mutation' => self::lines(<<<'CASES'
mkdir parents :: mkdir -pv tmp/a/b tmp/a
mkdir aliases :: mkdir --parents --verbose tmp/a/b
mkdir missing parent :: mkdir tmp/no/a
touch files :: touch a.txt tmp/new; cat tmp/new
touch no create :: touch -c tmp/new; test -e tmp/new
cp recursive :: cp -rv sub tmp/copied; ls -R tmp/copied
cp recursive aliases :: cp -R sub tmp/r; cp -a sub tmp/a; ls tmp
cp force :: cp -f a.txt b.txt; cat b.txt
cp noclobber :: cp -n a.txt b.txt; cat b.txt
cp multi source :: cp a.txt b.txt tmp; ls tmp
cp multi source error :: cp a.txt missing b.txt tmp; ls tmp
mv force verbose :: mv -fv a.txt b.txt; cat b.txt
mv noclobber :: mv -n a.txt b.txt; cat b.txt
mv into directory :: mv a.txt b.txt tmp; ls tmp
rm regular :: rm -v a.txt; test -f a.txt
rm recursive :: rm -r sub; test -d sub
rm recursive uppercase :: rm -R sub; test -d sub
rm directory :: rm -d tmp
rmdir alias :: rmdir tmp
rmdir nonempty :: rmdir sub
rm force absent :: rm -f missing
mktemp file and directory :: mktemp; mktemp -dt -p tmp 'my.XXX'; ls tmp
mktemp collision :: mktemp fixed.XXX; mktemp fixed.XXX
truncate alias :: truncate --size=0 a.txt; wc -c a.txt
truncate nonzero :: truncate -s 1 a.txt
tee independent destinations :: echo hi | tee tmp/one tmp/two; cat tmp/one tmp/two
tee append :: echo new | tee -a a.txt; echo tail | tee --append a.txt; tail -2 a.txt
split lines :: split -l2 a.txt tmp/line; cat tmp/lineaa
split bytes decimal :: split -d -a3 -b5 a.txt tmp/part; ls tmp
split chunks :: split -n3 a.txt tmp/chunk; ls tmp
csplit by line :: csplit -s -f tmp/p -n3 a.txt 3; cat tmp/p000 tmp/p001
csplit by pattern :: csplit -f tmp/p a.txt '/beta/'; cat tmp/p00 tmp/p01
ln copies content :: ln -v a.txt tmp/link; cat tmp/link
ln forced replacement :: ln -f a.txt b.txt; cat b.txt
ln symbolic unsupported :: ln -s a.txt tmp/link
CASES
            ),
            'refusals' => self::lines(<<<'CASES'
host bash refused :: bash
host sh refused :: sh
host Python refused :: python
host Python 3 refused :: python3
curl refused :: curl example.invalid
wget refused :: wget example.invalid
sleep refused :: sleep 1
patch command refused :: patch
shell history refused :: history
CASES
            ),
            'long-options' => self::longOptions(),
            ...self::engineGroups(),
            ...self::limitGroups(),
        ];
    }

    /** @return array<string, string> */
    private static function lines(string $lines): array
    {
        $cases = [];
        foreach (explode("\n", $lines) as $line) {
            [$name, $command] = explode(' ::', $line, 2);
            if (array_key_exists($name, $cases)) {
                throw new \LogicException("Duplicate VFS vector name: {$name}");
            }
            $cases[$name] = ltrim($command, ' ');
        }

        return $cases;
    }

    /** Exercise both spellings of aliases whose targets appear in other families. */
    private static function longOptions(): array
    {
        $cases = self::lines(<<<'CASES'
base64 wrap long :: base64 --wrap=8 a.txt
sort aliases :: sort --reverse --unique --ignore-case --numeric-sort --field-separator=, --key=2,2 data.csv
xargs maximum and delimiter long :: printf 'one,two,three' | xargs --delimiter=, --max-args=2 echo
xargs null long :: printf 'one\0two\0' | xargs --null echo
xargs skip empty long :: printf '' | xargs --no-run-if-empty echo not-run
CASES
        );

        $values = [
            '-m' => '1',
            '-A' => '2',
            '-B' => '2',
            '-C' => '2',
            '-e' => 'alpha',
        ];
        foreach (['grep', 'rg'] as $name) {
            $spec = VfsCommandSpecRegistry::get($name);
            foreach ($spec->longAliases as $alias => $short) {
                $flag = isset($values[$short]) ? $alias.'='.$values[$short] : $alias;
                $pattern = $short === '-e' ? '' : ' alpha';
                $cases["{$name} {$alias}"] = "{$name} {$flag}{$pattern} a.txt";
            }
        }

        return $cases;
    }
    private static function engineGroups(): array
    {
        return [
            'printf' => self::lines(<<<'CASES'
empty format :: printf ''
missing format :: printf
format recycled :: printf '<%s:%d>\n' a 2 b 4 c 8
missing data default :: printf '<%s:%d:%f>\n'
constant with extra operands :: printf constant a b c
literal percent :: printf '100%% ok\n'
string precision and field alignment :: printf '[%8.3s][%-8s]\n' abcdef abc
dynamic width and precision :: printf '[%*.*s]\n' 7 3 hello
dynamic negative width :: printf '[%*s]\n' '-7' abc
dynamic negative precision :: printf '[%.*s]\n' '-2' abc
signed flags :: printf '%+d % d %05d %-5d\n' 7 7 7 7
signed negative :: printf '%05d\n' '-7'
integer precision :: printf '%5.3d %.0d\n' 7 0
integer bases :: printf '%d %i %u %o %x %X\n' 0x10 010 12 16 255 255
alternate form :: printf '%#x %#X %#o\n' 16 16 8
character :: printf '%c-%c\n' A 'é'
numeric character literal :: printf '%d\n' "'A"
decimal floats :: printf '%.2f %.2F\n' 1.125 1.375
scientific floats :: printf '%.2e %.2E %.3g %.3G\n' 1234 1234 1234 1234
floating invalid numeric :: printf '%f\n' invalid
integer prefix and garbage :: printf '%d\n' 12suffix
format escapes :: printf 'A\tB\rC\nD\\E\141\x62\n'
escape bytes piped :: printf '\000\377' | xxd -p
escaped argument :: printf '<%b>\n' 'one\ttwo\n\x41\0101'
escape stop :: printf 'before:%b:after\n' 'x\cy' second
format stop :: printf 'before\cafter'
unknown escapes :: printf '%b\n' 'x\qy'
quote empty :: printf '%q\n' ''
quote whitespace and quotes :: printf '%q\n' 'a b' "it's" 'a"b' '*.txt'
quote operators and dash :: printf '%q\n' 'a|b' 'a>b' '$HOME' '-n' '(abc)'
quote escapes :: printf '%q\n' '\n' 'à漢'
quote literal tabs :: printf 'a\tb\n' | xargs -n1 printf '%q\n'
unsupported conversion :: printf '%p' 1
trailing percent :: printf 'trailing %'
missing precision :: printf '%.s\n' hello
width limit :: printf '%1048577s' hello
precision limit :: printf '%.1048577s' hello
dynamic precision limit :: printf '%.*f' 999999999 1
zero-padded dynamic width limit :: printf '%0*d' 999999999 1
output growth limit :: printf '%1048576s' a b c d e
CASES
            ),
            'awk' => self::lines(<<<'CASES'
default action for pattern :: awk '/alpha/' a.txt
implicit whole record :: awk '{ print }' a.txt
begin end and fields :: awk -F, -v OFS=: 'BEGIN {print "start"} NR>1 {print $1,$2} END {print NR}' data.csv
assignments and aggregate :: awk -F, -v base=10 'NR>1 {s+=$2} END { print base+s }' data.csv
record counters across files :: awk '{ print NR,FNR,NF,FILENAME }' a.txt b.txt
skip record :: awk 'NR==2 { next } { print NR,$0 }' a.txt
skip file :: awk 'FNR==2 {nextfile} { print $0 } END {print NR}' a.txt b.txt
explicit exit :: awk 'NR==2 {exit 7} {print} END {print "end"}' a.txt
empty input begin end :: awk 'BEGIN{print "begin"} END{print NR}' empty
separator regex :: awk -F '[, ]+' '{print $NF,NF}' data.csv
separator empty :: awk -F '' 'NR==1 {print NF,$1,$2}' café.txt
runtime separator :: awk 'BEGIN{FS=",";OFS="|";ORS="."} {print $1,$NF}' data.csv
record separator :: printf 'a:b:c' | awk 'BEGIN{RS=":"} {print NR,$0}'
field compound assignment :: awk -F, 'NR==2 {$2+=4; print $2,$0}' data.csv
record replacement updates fields :: awk 'NR==1 {$0="a b c"; print $2,NF}' a.txt
field extension :: awk 'NR==1 {$4="x"; print NF,$0}' a.txt
field 0 :: awk 'NR==1 {print $0,$(1+0)}' a.txt
boolean and comparison :: awk -F, 'NR>1 && ($2>=7 || $3=="blue") {print $1}' data.csv
if else branches :: awk -F, 'NR>1 {if ($2>3) print "high",$1; else print "low",$1}' data.csv
while break continue :: awk 'BEGIN {i=0; while(i<6) {i++; if(i==2)continue; if(i==4)break; print i}}'
do while :: awk 'BEGIN {i=0; do {print i; i++} while(i<3)}'
for increment :: awk 'BEGIN {for(i=0;i<3;i++) print i}'
for in and delete :: awk 'BEGIN {a["b"]=2; a["a"]=1; delete a["b"]; for(k in a) print k,a[k]}'
array membership :: awk 'BEGIN {a["a"]=1; print ("a" in a),("b" in a)}'
array count :: awk -F, 'NR>1 {c[$3]++} END {for(t in c) print t,c[t]}' data.csv
multidimensional array :: awk 'BEGIN {a[1,2]="pair"; print a[1,2]}'
array delete all :: awk 'BEGIN {a[1]=2; delete a; print (1 in a)}'
arithmetic and power :: awk 'BEGIN{print 2+3*4,2^3,9%4,8/2,-3}'
assign and increment value :: awk 'BEGIN {a=2; print a++,++a,a--; a*=2; a-=1; print a}'
ternary and concat :: awk -F, 'NR>1 {print $1 ":" ($2>3 ? "high" : "low")}' data.csv
range inclusive and repeat :: awk '/alpha/,/beta/ {print NR,$0}' a.txt b.txt
regex match operators :: awk '$0 ~ /^a/ && $0 !~ /bet/ {print NR,$0}' a.txt
regex inside expression :: awk '{print /alpha/}' a.txt
numeric and string comparisons :: awk 'BEGIN {print ("2"<"10"),(2<10),(2=="2"),("02"==2)}'
truthiness :: awk 'BEGIN {print !0,!"",!"0",!1}'
length index substr :: awk 'BEGIN {print length("élan"),index("abc","b"),substr("abc",2,3)}'
substr negative offset :: awk 'BEGIN {print substr("abcdef",0,3),substr("abcdef",4,2)}'
split :: awk 'BEGIN {n=split("a-b-c",a,"-"); print n,a[2]}'
split regex :: awk 'BEGIN {print split("a,,b, c",a,/[, ]+/),a[2]}'
sub and gsub :: awk '{n=sub(/a/,"< & >"); m=gsub(/a/,"A"); print n,m,$0}' a.txt
sub with target :: awk 'BEGIN {s="abcabc"; print gsub(/a/,"&!",s),s}'
match metadata :: awk 'BEGIN {print match("hello",/ll/),RSTART,RLENGTH; print match("hello",/w/),RSTART,RLENGTH}'
awk printf and sprintf :: awk -F, 'NR>1 {printf "%s:%04d\\n", toupper($1), $2} END{print sprintf("%.1f", 1.25)}' data.csv
case conversion :: awk 'BEGIN {print tolower("ÉA"), toupper("éb")}'
math builtins :: awk 'BEGIN {printf "%d %.2f %.2f %.2f %.2f %.2f %.2f\\n", int(-3.9),sqrt(4),exp(0),log(1),sin(0),cos(0),atan2(1,1)}'
random bounds :: awk 'BEGIN {srand(17); n=rand(); print (n>=0 && n<=1)}'
invalid executable redirection :: awk '{print $0 > "tmp/out"}' a.txt
invalid getline :: awk 'BEGIN {getline}'
invalid system call :: awk 'BEGIN {system("echo")}'
unknown function :: awk 'BEGIN {foo(1)}'
unsupported user function :: awk 'function f() {return 1} BEGIN{print f()}'
missing program :: awk
parse error :: awk 'BEGIN { print (1 + }'
invalid regex :: awk '$0 ~ /[/' a.txt
division by zero :: awk 'BEGIN {print 1/0}'
operation cap :: awk 'BEGIN {for (i=0;i<999999;i++) {}}'
field capacity guard :: awk 'BEGIN {$999999999=1; print NF}'
string capacity guard :: awk 'BEGIN {s="a"; for(i=0;i<30;i++) s=s s; print length(s)}'
CASES
            ),
            'sed' => self::lines(<<<'CASES'
identity :: sed '' a.txt
first substitution per line :: sed 's/a/A/' a.txt
global substitution :: sed 's/a/A/g' a.txt
ignore-case substitution :: sed 's/ALPHA/winner/i' a.txt
indexed substitution :: sed 's/a/A/2' a.txt
indexed and global :: sed 's/a/A/2g' a.txt
print replacement only :: sed -n 's/alpha/A/p' a.txt
basic regex group :: sed 's/\(alp\)ha/[\1-&]/' a.txt
extended regex group :: sed -E 's/(alp)ha/[\1-&]/' a.txt
extended regex alias :: sed -r 's/(a|e)/X/g' a.txt
delimiter escaping :: sed 's#alpha#x\#y#' a.txt
backslash replacement :: sed 's/a/\\&/' a.txt
numeric and last addresses :: sed -n '1p;$p' a.txt
range numbers :: sed -n '2,3p' a.txt
range begin number end regex :: sed -n '2,/alpha/p' a.txt
range regex same-line endpoint :: sed -n '/alpha/,/alpha/p' a.txt
negated range :: sed -n '2,3!p' a.txt
step addressing :: sed -n '1~2p' a.txt
next-relative address :: sed -n '1,+1p' a.txt
delete addressed lines :: sed '/alpha/d' a.txt
quit prints current :: sed '2q' a.txt
quiet quit :: sed '2Q' a.txt
print line numbers :: sed -n '=' a.txt
translate :: sed 'y/abc/ABC/' a.txt
append text :: sed '2a appended' a.txt
insert text :: sed '2i inserted' a.txt
replace with text :: sed '2,3c replacement' a.txt
group commands :: sed -n '/alpha/{s/a/A/g;p;}' a.txt
nested groups :: sed -n '/alpha/{1{p;};}' a.txt
next input :: sed -n 'n;p' a.txt
join next input :: sed -n 'N;p' a.txt
print first logical line :: sed -n 'N;P' a.txt
delete first logical line :: sed -n 'N;/beta/D;p' a.txt
use hold space :: sed -n '1h;2g;2p' a.txt
append to hold space :: sed -n '1h;2H;3g;3p' a.txt
append hold to pattern :: sed -n '1h;2G;2p' a.txt
exchange hold and pattern :: sed -n '1h;2x;2p' a.txt
several expressions :: sed -e 's/alpha/A/' -e 's/beta/B/' a.txt
separate files :: sed -ns '1p;$p' a.txt b.txt
concatenated files :: sed -n '1p;$p' a.txt b.txt
quiet alias :: sed --quiet '2p' a.txt
silent, expression, regexp and separate aliases :: sed --silent --separate --regexp-extended --expression='/^(alpha|beta)$/p' a.txt b.txt
versioned overwrite :: sed -i 's/alpha/A/g' a.txt; cat a.txt
in-place no-op :: sed --in-place 's/missing/A/' a.txt; cat a.txt
governed document patch :: sed -i 's/alpha/A/g' /docs/note; cat /docs/note
in-place suffix refused :: sed -i.bak 's/a/b/' a.txt
in-place stdin refused :: cat a.txt | sed -i 's/a/b/'
in-place structured record refused :: sed -i 's/Ada/Bob/' /records/row.json
unterminated substitution :: sed 's/a/b' a.txt
unterminated address :: sed '/alpha' a.txt
empty regex refused :: sed 's//x/' a.txt
file command refused :: sed 'w tmp/out' a.txt
branching refused :: sed 'b done' a.txt
empty input :: sed -n '1p' empty
leave final missing newline :: sed 's/Ada/Cy/' obj.json
CASES
            ) + [
                'pattern space growth bounded' => "printf 'a\\n' | sed '".implode(';', array_fill(0, 40, 's/a/aa/g'))."'",
                'hold space growth bounded' => "printf 'abcdef\\n' | sed '".implode(';', array_fill(0, 40, 'h;G'))."'",
            ],
            'jq' => self::lines(<<<'CASES'
identity pretty with insertion order :: jq . obj.json
compact :: jq -c . obj.json
raw strings :: jq -r .name obj.json
raw no newline join :: jq -j '.rows[].key' obj.json
field quoting :: jq '."name"' obj.json
null and missing :: jq '.nil, .missing' obj.json
nested indexing :: jq '.rows[0].n, .rows[-1].key' obj.json
string indexing and slicing :: jq -n '"élan"[0], "élan"[1:3]'
array slicing :: jq -c '.rows[0:2], .rows[-2:], .rows[:1]' obj.json
optional access :: jq '.missing[]?, .name[0]?' obj.json
quoted key index :: jq '.["name"]' obj.json
object construction :: jq -c '{person:.name, count:(.rows|length), missing}' obj.json
computed keys :: jq -c '{(.name):.ok}' obj.json
object shorthand :: jq -c '{name,ok}' obj.json
array construction :: jq -c '[.rows[].n, .missing]' obj.json
empty stream :: jq 'empty' obj.json
pipe select map :: jq -c '.rows | map(select(.n >= 2)) | map(.key)' obj.json
alternate falsy and null :: jq -n 'false // 2, null // 3, 0 // 4'
conditional and boolean :: jq 'if .ok and (.name | length > 1) then .name elif .ok or false then 2 else null end' obj.json
boolean not :: jq -n 'false|not'
comparisons :: jq -n '1==1, 1!=2, 1<2, 1<=1, 2>1, 2>=2'
arithmetic :: jq -n '(2+3*4),(8/2),(9%4),(-2)'
string and array arithmetic :: jq -nc '("ab"+"cd"), ([1,2]+[3]), ([1,2,1]-[1]), ("a,b,c"/",")'
object shallow and deep merge :: jq -nc '({a:{x:1}}+{a:{y:2}}), ({a:{x:1}}*{a:{y:2}})'
else on falsy exit :: jq -e '.missing' obj.json
truthy zero exit :: jq -e '.rows|length' obj.json
no result exit :: jq -e 'empty' obj.json
slurp JSON lines :: jq -cs 'map(.n)' paged.ndjson
stream JSON lines :: jq -c .n paged.ndjson
long option raw :: jq --raw-output .name obj.json
long output compact :: jq --compact-output .rows obj.json
long slurp :: jq --slurp length paged.ndjson
long null input :: jq --null-input 'null'
long status :: jq --exit-status .ok obj.json
long join :: jq --join-output '.rows[].key' obj.json
keys and values :: jq -c 'keys, values' obj.json
has array and key :: jq -c '(has("rows")), (.rows|has(2)), (.rows|has(-1))' obj.json
entries roundtrip :: jq -c 'to_entries | from_entries' obj.json
transform entries with unsupported update :: jq -c 'with_entries(.key |= ascii_upcase)' obj.json
transform entries by construction :: jq -c 'with_entries({key:(.key|ascii_upcase),value:.value})' obj.json
sort and unique :: jq -nc '[2,3,2,1] | (sort,unique,reverse)'
sort_by and group_by :: jq -c '.rows| (sort_by(.n), group_by(.key), unique_by(.key))' obj.json
reduction :: jq -nc '[3,2,4] | (add,min,max,first,last)'
min max by :: jq -c '.rows| (min_by(.n),max_by(.n))' obj.json
to numeric and to string :: jq -n '("2"|tonumber), (2|tostring)'
type all shapes :: jq -n 'null,false,0,"",[1],{a:1}|type'
lowercase and uppercase :: jq -n '"éMix" | ascii_downcase,ascii_upcase'
split and join :: jq -n '"a.b..c" | split(".") | join("|")'
test with flags :: jq -n '"AbC" | test("abc";"i")'
starts ends and trim :: jq -n '"abcd" | startswith("a"),endswith("cd"),ltrimstr("a"),rtrimstr("cd")'
contains recursive structures :: jq -n '{a:[1,2],b:"abc"}|contains({a:[2],b:"b"})'
flatten depth :: jq -nc '[1,[2,[3]],4] | flatten, flatten(1)'
range with one and two arguments :: jq -nc '[range(1;5),range(3)]'
range step unsupported :: jq -n 'range(1;5;2)'
range descending is empty :: jq -n '[range(5;1)]'
any/all predicates :: jq -n '[true,false,1] | any, all, any(.==1), all(.!=null)'
first last generators :: jq -n 'first(range(4)),last(range(4))'
string interpolation :: jq -r '"Hello \(.name) \(.rows|length)"' obj.json
single quoted jq strings :: jq -r "select(.name == 'Ada') | .name" obj.json
csv formatting :: jq -nr '["a,b", "a\"b", null, 2] | @csv'
tsv formatting :: jq -nr '["a\tb", "c\nd", null, 2] | @tsv'
representation formats :: jq -nr '"a b\n" | @json,@text,@uri,@base64'
base64 reverse format :: jq -nr '"YWJj" | @base64d'
division by zero :: jq -n '1/0'
type error :: jq -n '1 | length'
invalid regex :: jq -n '"abc" | test("[")'
invalid program :: jq '.rows[' obj.json
invalid JSON :: jq . a.txt
unexpected trailing bytes :: jq . <<< '1junk'
empty JSON input :: jq . empty
unsupported assignment :: jq '.name = "new"' obj.json
unsupported variables :: jq '$value' obj.json
unsupported bindings :: jq '.rows as $rows | $rows' obj.json
unsupported definition :: jq 'def f: .; f' obj.json
range expansion cap :: jq -n '[range(1000000000)]'
string multiplication unsupported :: jq -n '"ab" * 2'
CASES
            ) + [
                'string concatenation bounded' => "jq -n '\"abcdefgh\"".str_repeat(' | (. + .)', 30)."'",
                'wide cartesian expansion bounded' => "jq -n 'range(2000) | range(2000)'",
            ],
            'diff' => self::lines(<<<'CASES'
normal changed and deleted lines :: diff a.txt b.txt
normal reverse :: diff b.txt a.txt
identical silent :: diff a.txt a.txt
identical reported :: diff -s a.txt a.txt
brief :: diff -q a.txt b.txt
unified :: diff -u a.txt b.txt
unified context zero :: diff -U0 a.txt b.txt
unified context one :: diff -U 1 a.txt b.txt
case blind :: diff -i a.txt b.txt
whitespace blind :: diff -w a.txt gaps.txt
whitespace runs :: diff -b a.txt gaps.txt
ignore blank lines :: diff -B a.txt gaps.txt
new file :: diff -N missing b.txt
missing path without -N :: diff missing b.txt
left stdin :: cat a.txt | diff - b.txt
right stdin :: cat b.txt | diff a.txt -
stdin on both sides :: cat a.txt | diff - -
diff status to shell :: diff -q a.txt b.txt || echo diff-status:$?
directory recursive :: diff -r sub tmp
directory shallow :: diff sub tmp
long unified :: diff --unified a.txt b.txt
long brief :: diff --brief a.txt b.txt
long recursive :: diff --recursive sub tmp
long comparison normalization :: diff --ignore-case --ignore-all-space --ignore-space-change --ignore-blank-lines a.txt gaps.txt
long report equality :: diff --report-identical-files a.txt a.txt
long missing files :: diff --new-file missing b.txt
binary content :: diff bytes.bin a.txt
missing operands :: diff a.txt
CASES
            ) + [
                'newline appended' => ['command' => 'diff -u before after', 'fixture_fs' => ['/files/before' => 'one', '/files/after' => "one\n"]],
                'newline removed' => ['command' => 'diff -u before after', 'fixture_fs' => ['/files/before' => "one\n", '/files/after' => 'one']],
                'missing newline both sides' => ['command' => 'diff before after', 'fixture_fs' => ['/files/before' => 'one', '/files/after' => 'two']],
                'hunks merge at overlapping context' => ['command' => 'diff -U2 before after', 'fixture_fs' => ['/files/before' => "0\n1\n2\n3\n4\n5\n6\n", '/files/after' => "0\nx\n2\n3\n4\ny\n6\n"]],
                'hunks remain separate at small context' => ['command' => 'diff -U1 before after', 'fixture_fs' => ['/files/before' => "0\n1\n2\n3\n4\n5\n6\n", '/files/after' => "0\nx\n2\n3\n4\ny\n6\n"]],
                'duplicate lines pick a stable edit script' => ['command' => 'diff before after', 'fixture_fs' => ['/files/before' => "b\na\na\nc\n", '/files/after' => "a\nb\na\nc\n"]],
            ],
        ];
    }

    private static function limitGroups(): array
    {
        return [
            'limits-paging' => [
                'ls first page' => ['command' => 'ls -a', 'budget' => ['maxEntries' => 3]],
                'ls second page' => ['command' => 'ls -a', 'cursor_from' => 'ls -a', 'budget' => ['maxEntries' => 3]],
                'ls cursor cannot cross paths' => ['command' => 'ls sub', 'cursor_from' => 'ls -a', 'budget' => ['maxEntries' => 2]],
                'find first page' => ['command' => "find . -name '*.txt'", 'budget' => ['maxEntries' => 2]],
                'find second page' => ['command' => "find . -name '*.txt'", 'cursor_from' => "find . -name '*.txt'", 'budget' => ['maxEntries' => 2]],
                'find cursor binds flags' => ['command' => 'find . -type f', 'cursor_from' => "find . -name '*.txt'", 'budget' => ['maxEntries' => 2]],
                'find file scan cap' => ['command' => 'find . -type f', 'budget' => ['maxFiles' => 2]],
                'find piped skip truncation text' => ['command' => 'find . -type f | wc -l', 'budget' => ['maxEntries' => 2]],
                'first pageable command owns cursor' => ['command' => 'ls .; find . -type f', 'budget' => ['maxEntries' => 2]],
                'cat collection page' => ['command' => 'cat paged.ndjson', 'budget' => ['maxEntries' => 1]],
                'cat collection second page' => ['command' => 'cat paged.ndjson', 'cursor_from' => 'cat paged.ndjson', 'budget' => ['maxEntries' => 1]],
                'cat pipe drains all pages' => ['command' => 'cat paged.ndjson | wc -l', 'budget' => ['maxEntries' => 1]],
                'no eligible cursor recipient' => ['command' => 'echo hello', 'cursor_from' => 'cat paged.ndjson', 'budget' => ['maxEntries' => 1]],
                'malformed cursor' => ['command' => 'ls .', 'cursor' => 'invalid cursor'],
                'short display read lines' => ['command' => 'cat a.txt', 'budget' => ['maxBytes' => 6]],
                'cat pipe bypasses display cap' => ['command' => 'cat a.txt | tail -n 1', 'budget' => ['maxBytes' => 6]],
                'redirection bypasses display cap' => ['command' => 'cat a.txt > tmp/a; wc -c tmp/a', 'budget' => ['maxBytes' => 6]],
                'line cap sums group output' => ['command' => "printf '%70s' a; printf '%70s' b", 'budget' => ['maxOutputBytes' => 100]],
                'output cap cuts at valid UTF-8' => ['command' => "printf '%99s%s%s' a é z", 'budget' => ['maxOutputBytes' => 100]],
                'tree depth and entries' => ['command' => 'tree .', 'budget' => ['maxDepth' => 1, 'maxEntries' => 2]],
                'du walk bounded by files' => ['command' => 'du .', 'budget' => ['maxFiles' => 2]],
                'grep match count budget' => ['command' => 'grep alpha a.txt', 'budget' => ['maxMatches' => 1]],
                'grep file scan budget' => ['command' => 'grep -r alpha .', 'budget' => ['maxFiles' => 2]],
                'grep line display budget' => ['command' => 'grep alpha long.txt', 'budget' => ['maxLineLength' => 80], 'fixture_fs' => ['/files/long.txt' => str_repeat('alpha', 30)."\n"]],
                'xargs item budget' => ['command' => "printf 'a\\nb\\nc\\n' | xargs -n1 echo", 'budget' => ['maxEntries' => 2]],
                'split prechecks output part count' => ['command' => 'split -b1 a.txt tmp/part', 'budget' => ['maxFiles' => 2]],
                'archive prechecks file count' => ['command' => 'tar -cf fixture.tar *.txt', 'budget' => ['maxFiles' => 2]],
                'zip expansion cap' => ['command' => 'zip fixture.zip a.txt; unzip -p fixture.zip', 'budget' => ['maxBytes' => 1]],
                'gunzip expansion cap' => ['command' => 'gzip a.txt > tmp/a.gz; gunzip tmp/a.gz', 'budget' => ['maxBytes' => 1]],
            ],
        ];
    }
}
