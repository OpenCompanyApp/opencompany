<?php

namespace Tests\Feature\Api\V1;

use App\Models\PolicyGrant;
use App\Models\User;
use Illuminate\Database\QueryException;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\DB;
use Tests\TestCase;

/** Verifies the PostgreSQL storage invariant independently of HTTP validation. */
class ApprovalGrantConstraintTest extends TestCase
{
    use RefreshDatabase;

    public function test_postgres_rejects_bad_pins_and_preserves_unpinned_grants(): void
    {
        if (DB::getDriverName() !== 'pgsql') {
            $this->markTestSkipped('PostgreSQL constraint.');
        }

        $agent = User::factory()->agent()->create(['workspace_id' => $this->workspace->id]);
        $grant = [
            'workspace_id' => $this->workspace->id,
            'agent_id' => $agent->id,
            'tool_slug' => 'scope_tool',
            'scope' => 'always',
        ];

        // The savepoint keeps the connection usable after the failed INSERT.
        try {
            DB::transaction(fn () => PolicyGrant::create($grant + ['exact_call' => str_repeat('A', 64)]));
            $this->fail('The database accepted an invalid call digest.');
        } catch (QueryException $error) {
            $this->assertSame('23514', $error->getCode());
            $this->assertStringContainsString('policy_grants_exact_call_check', $error->getMessage());
        }

        $this->assertNull(PolicyGrant::create($grant + ['exact_call' => null])->fresh()->exact_call);
        $digest = str_repeat('a', 64);
        $this->assertSame($digest, PolicyGrant::create($grant + ['exact_call' => $digest])->fresh()->exact_call);
    }
}
