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
