<?php

namespace Tests\Feature;

use App\Domain\Files\Application\ManageWorkspaceDisks;
use App\Domain\Web\Safety\WebRequestGuard;
use App\Models\WorkspaceDisk;
use App\Services\FileSystemService;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Storage;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;
use Tests\TestCase;

/** Exercises the shared adapter builder, including configurations saved before egress checks. */
class WorkspaceStorageEgressTest extends TestCase
{
    use RefreshDatabase;

    public function test_sftp_receives_a_vetted_address_and_every_build_rechecks_dns(): void
    {
        $this->app->instance(WebRequestGuard::class, new class extends WebRequestGuard
        {
            private int $resolutions = 0;

            protected function resolveIpAddresses(string $host): array
            {
                return ++$this->resolutions === 1 ? ['8.8.8.8'] : ['8.8.8.8', '10.0.0.2'];
            }
        });
        $disk = $this->disk('sftp', ['host' => 'storage.example', 'port' => '2222', 'username' => 'remote', 'password' => 'fixture']);
        $adapter = Storage::fake('local');
        Storage::shouldReceive('build')->once()->withArgs(fn (array $config) => $config['driver'] === 'sftp'
            && $config['host'] === '8.8.8.8' && $config['port'] === 2222)->andReturn($adapter);

        $files = app(FileSystemService::class);
        $this->assertSame($adapter, $files->getDisk($this->workspace->id, $disk->id));
        $this->expectException(ValidationException::class);
        $files->getDisk($this->workspace->id, $disk->id);
    }

    public function test_s3_checks_the_actual_signed_destination_after_the_initial_dns_check(): void
    {
        $this->app->instance(WebRequestGuard::class, new class extends WebRequestGuard
        {
            private int $resolutions = 0;

            protected function resolveIpAddresses(string $host): array
            {
                return ++$this->resolutions === 1 ? ['8.8.8.8'] : ['127.0.0.1'];
            }
        });
        $disk = $this->disk('s3', [
            'endpoint' => 'https://storage.example', 'key' => 'fixture-key', 'secret' => 'fixture-secret',
            'region' => 'us-east-1', 'bucket' => 'workspace-files',
        ]);

        // The build sees the public address. The actual request sees the
        // changed answer and is denied before handing it to cURL.
        $adapter = $disk->buildFilesystem();
        try {
            $adapter->directories('/');
            $this->fail('The S3 request bypassed the destination check.');
        } catch (\League\Flysystem\UnableToListContents $error) {
            $this->assertInstanceOf(ValidationException::class, $error->getPrevious());
        }
    }

    public function test_allowed_s3_request_uses_the_pinned_host_and_rejects_redirects(): void
    {
        if (! function_exists('pcntl_fork')) {
            $this->markTestSkipped('The loopback storage fixture needs pcntl.');
        }

        // A DNS-only name ensures an allowed connection reaches the fixture
        // only through the pin. The second response redirects to the same
        // allowed host so a second request would reveal transport following.
        $listener = stream_socket_server('tcp://127.0.0.1:0');
        $this->assertIsResource($listener);
        $port = parse_url('tcp://'.stream_socket_get_name($listener, false), PHP_URL_PORT);
        $this->assertIsInt($port);
        $fixture = pcntl_fork();
        if ($fixture === 0) {
            $this->serveS3Fixture($listener, $port);
        }
        fclose($listener);
        $this->assertGreaterThan(0, $fixture);

        config(['filesystems.workspace_storage.allowed_private_targets' => ['storage-fixture.invalid']]);
        $this->app->instance(WebRequestGuard::class, new class extends WebRequestGuard
        {
            protected function resolveIpAddresses(string $host): array
            {
                return $host === 'storage-fixture.invalid' ? ['127.0.0.1'] : [];
            }
        });

        try {
            $disk = $this->disk('s3', [
                'endpoint' => "http://storage-fixture.invalid:{$port}", 'key' => 'fixture-key', 'secret' => 'fixture-secret',
                'region' => 'us-east-1', 'bucket' => 'fixture-bucket',
            ]);
            $this->assertSame(['example'], $disk->buildFilesystem()->directories('/'));
            $this->expectException(ValidationException::class);
            app(ManageWorkspaceDisks::class)->testConnection($disk);
        } finally {
            pcntl_waitpid($fixture, $status);
            $this->assertTrue(pcntl_wifexited($status) && pcntl_wexitstatus($status) === 0);
        }
    }

    /** @param resource $listener */
    private function serveS3Fixture($listener, int $port): never
    {
        $body = '<?xml version="1.0"?><ListBucketResult><Name>fixture-bucket</Name><IsTruncated>false</IsTruncated><CommonPrefixes><Prefix>example/</Prefix></CommonPrefixes></ListBucketResult>';
        $responses = [
            "200 OK\r\nContent-Type: application/xml\r\nContent-Length: ".strlen($body)."\r\nConnection: close\r\n\r\n".$body,
            "302 Found\r\nLocation: http://storage-fixture.invalid:{$port}/second\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ];
        foreach ($responses as $response) {
            $request = @stream_socket_accept($listener, 5);
            if (! is_resource($request)) {
                exit(1);
            }
            stream_set_timeout($request, 5);
            $headers = '';
            while (($line = fgets($request)) !== false && $line !== "\r\n") {
                $headers .= $line;
            }
            if (! str_contains($headers, "Host: storage-fixture.invalid:{$port}")) {
                exit(2);
            }
            fwrite($request, 'HTTP/1.1 '.$response);
            fclose($request);
        }

        exit(is_resource(@stream_socket_accept($listener, 1)) ? 3 : 0);
    }

    public function test_allowlist_is_operator_owned_and_cannot_enable_metadata(): void
    {
        $trusted = $this->disk('sftp', [
            'host' => '10.0.0.2', 'username' => 'remote',
            // Older callers could persist arbitrary config keys.
            'driver' => 'local',
        ]);
        $blocked = $this->disk('s3', [
            'endpoint' => 'https://[fd00:ec2:0:0:0:0:0:254]', 'key' => 'fixture-key', 'secret' => 'fixture-secret',
            'region' => 'us-east-1', 'bucket' => 'workspace-files',
        ]);

        config(['filesystems.workspace_storage.allowed_private_targets' => ['10.0.0.0/8', 'fd00::/8']]);
        $this->assertInstanceOf(\League\Flysystem\PhpseclibV3\SftpAdapter::class, $trusted->buildFilesystem()->getAdapter());
        $this->expectException(ValidationException::class);
        app(ManageWorkspaceDisks::class)->testConnection($blocked);
    }

    /** @param array<string, mixed> $config */
    private function disk(string $driver, array $config): WorkspaceDisk
    {
        return WorkspaceDisk::create([
            'id' => (string) Str::uuid(),
            'workspace_id' => $this->workspace->id,
            'name' => (string) Str::uuid(),
            'driver' => $driver,
            'config' => $config,
            'enabled' => true,
        ]);
    }
}
