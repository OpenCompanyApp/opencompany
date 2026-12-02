<?php

use App\Domain\Authorization\Application\AuthorizationLedger;
use App\Domain\Authorization\Engine\PolicyEngine;

/*
 * These fixtures are a byte-level contract for importing and verifying the
 * historical PHP ledger, independent of Eloquent and the database.
 */
it('matches the authorization hashes consumed by Rust', function () {
    $fixture = dirname(__DIR__, 2).'/conformance/authorization/php-hashes.fixture';
    $ledger = new AuthorizationLedger;
    $hash = new ReflectionMethod(AuthorizationLedger::class, 'hash');

    $row = [
        'workspace_id' => 'ws1',
        'sequence' => 1,
        'kind' => 'decision',
        'action' => 'policy.edit',
        'effect' => 'deny',
        'reason_code' => 'capability_required',
        'reason' => "Édition / 管理\u{2028}blocked",
        'actor_type' => 'human',
        'actor_id' => 'u-member',
        'on_behalf_of_id' => null,
        'resource_type' => 'workspace',
        'resource_id' => 'ws1',
        'policy_version' => PolicyEngine::VERSION,
        'policy_hash' => PolicyEngine::policyHash(),
        'correlation_id' => 'request-1',
        'run_id' => null,
        'details' => [
            'zeta' => [[
                'ClientToken' => 'placeholder',
                'cookiejar' => 'placeholder',
                'key_id' => 'key-7',
                'key_prefix' => 'oc_example',
                'path' => '/documents/世界',
            ], -0.0, 1.0, 1.0e-5, 1.0e17, true, null],
            '2' => 'two',
            '10' => 'ten',
            'message' => str_repeat('界', 250).'end',
            'plain_text' => 'placeholder',
            'private_key' => ['child' => 'placeholder'],
            'alpha' => ['beta' => 'B', 'alpha' => 'A', 'empty' => []],
        ],
        'trace' => ['action:policy.edit', 'workspace_boundary:ok', 'deny:capability_required'],
        'occurred_at' => '2026-11-23T12:15:01.123456+02:00',
    ];

    $previous = null;
    $record = [
        'policy_version' => PolicyEngine::VERSION,
        'policy_hash' => PolicyEngine::policyHash(),
        'entries' => [],
    ];
    $second = array_replace($row, [
        'sequence' => 2,
        'kind' => 'security_change',
        'action' => 'member.update_role',
        'effect' => 'allow',
        'reason_code' => 'changed',
        'reason' => null,
        'actor_id' => 'u-admin',
        'resource_type' => 'member',
        'resource_id' => 'member-7',
        'details' => [],
        'trace' => [],
        'occurred_at' => '2026-11-23T10:16:02Z',
    ]);

    foreach ([$row, $second] as $entry) {
        $redacted = $ledger->redact($entry['details']);
        $hashInput = array_replace($entry, [
            'details' => $redacted,
            'occurred_at' => new DateTimeImmutable($entry['occurred_at']),
            'prev_hash' => $previous,
        ]);
        $entryHash = $hash->invoke($ledger, $hashInput);
        $record['entries'][] = [
            'entry' => $entry,
            'previous_hash' => $previous,
            'redacted_details' => $redacted,
            'hash' => $entryHash,
        ];
        $previous = $entryHash;
    }

    $json = json_encode($record, JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_PRESERVE_ZERO_FRACTION)."\n";
    if (getenv('RECORD_AUTHZ_HASH_FIXTURES') === '1') {
        file_put_contents($fixture, $json);
    }
    expect($json)->toBe(file_get_contents($fixture));
});
