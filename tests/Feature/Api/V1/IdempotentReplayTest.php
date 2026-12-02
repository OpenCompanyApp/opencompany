<?php

namespace Tests\Feature\Api\V1;

use App\Http\Api\V1\ApiProblem;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\EmptyRequest;
use Illuminate\Support\Facades\Crypt;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Tests\TestCase;

/** Exercise the receipt claim on independent physical connections. */
class IdempotentReplayTest extends TestCase
{
    public function test_a_competing_connection_can_replay_the_first_committed_response(): void
    {
        $original = DB::getDefaultConnection();
        $connection = config("database.connections.{$original}");
        $file = null;
        $schema = null;

        if ($connection['driver'] === 'sqlite') {
            $file = tempnam(sys_get_temp_dir(), 'oc-replay-');
            $connection['database'] = $file;
            $connection['busy_timeout'] = 1;
        } else {
            // Real PostgreSQL row visibility and advisory locks without
            // touching the application tables in the runner's database.
            $schema = 'replay_'.Str::lower(Str::random(16));
            DB::statement('CREATE SCHEMA '.$schema);
            $connection['search_path'] = $schema;
        }

        config(['database.connections.replay_first' => $connection, 'database.connections.replay_competitor' => $connection]);
        DB::setDefaultConnection('replay_first');
        try {
            (require database_path('migrations/2026_12_02_120000_create_work_request_replays.php'))->up();
            // Roll forward legacy rows already present in installations.
            DB::table('work_request_replays')->insert([
                'scope_hash' => hash('sha256', json_encode(['actor', 'workspace', 'POST', 'api/v1/items', 'legacy'])),
                'payload_hash' => hash('sha256', '[]'),
                'body' => Crypt::encryptString('{"value":"original"}'),
                'expires_at' => now()->addMinutes(15),
            ]);
            (require database_path('migrations/2026_12_02_230002_add_response_metadata_to_work_request_replays.php'))->up();

            $replay = app(IdempotentReplay::class);
            $legacy = EmptyRequest::create('/api/v1/items', 'POST', server: ['HTTP_IDEMPOTENCY_KEY' => 'legacy']);
            $response = $replay->runForActor($legacy, 'actor', 'workspace', [], fn () => $this->fail('Legacy receipt was skipped.'), sensitive: true);
            self::assertSame(201, $response->getStatusCode());
            self::assertEqualsCanonicalizing(['no-store', 'private'], explode(', ', $response->headers->get('Cache-Control')));
            self::assertSame('{"value":"original"}', $response->getContent());

            $request = EmptyRequest::create('/api/v1/items', 'POST', server: ['HTTP_IDEMPOTENCY_KEY' => 'first']);
            $operation = function () use ($request, $replay) {
                DB::setDefaultConnection('replay_competitor');
                try {
                    $replay->runForActor($request, 'actor', 'workspace', [], fn () => $this->fail('Competing request entered the mutation.'));
                    self::fail('Competing request acquired the replay claim.');
                } catch (ApiProblem $problem) {
                    self::assertSame(409, $problem->getStatusCode());
                } finally {
                    DB::setDefaultConnection('replay_first');
                }

                return response()->json(['value' => 'accepted'], 202)->setEtag('original');
            };
            $first = $replay->runForActor($request, 'actor', 'workspace', [], $operation);

            DB::setDefaultConnection('replay_competitor');
            $retry = $replay->runForActor($request, 'actor', 'workspace', [], fn () => $this->fail('Committed retry entered the mutation.'));
            self::assertSame(202, $retry->getStatusCode());
            self::assertSame($first->getEtag(), $retry->getEtag());
            self::assertSame($first->getContent(), $retry->getContent());
        } finally {
            DB::setDefaultConnection($original);
            DB::purge('replay_first');
            DB::purge('replay_competitor');
            if ($file !== null) {
                unlink($file);
            }
            if ($schema !== null) {
                DB::statement('DROP SCHEMA '.$schema.' CASCADE');
            }
        }
    }
}
