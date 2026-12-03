<?php
// SPDX-License-Identifier: AGPL-3.0-only

use App\Domain\Events\EventLog;
use App\Jobs\IndexDocumentJob;
use App\Models\Document;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Contracts\Console\Kernel;
use Illuminate\Support\Facades\Hash;
use Illuminate\Support\Str;

// Executed on stdin by the production image. Use its models and hasher so
// Avok adopts PHP-created records and verifies a PHP-created password.
require '/app/vendor/autoload.php';
$app = require '/app/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

if ($argv[1] === 'enqueue') {
    // Whitespace takes the real indexing job's empty-document path with no provider call.
    $workspace = Workspace::findOrFail($argv[2]);
    $document = Document::forWorkspace($workspace)->whereKey($argv[3])->where('content', ' ')->sole();
    IndexDocumentJob::dispatch($document)->onQueue('rollback-ci');
    exit;
}

if ($argv[1] !== 'seed') {
    throw new InvalidArgumentException('Expected seed or enqueue.');
}

$owner = new User;
$owner->forceFill([
    'id' => (string) Str::uuid(),
    'name' => 'Rollback Owner',
    'type' => 'human',
    'email' => 'rollback@example.test',
    'email_verified_at' => now(),
    'password' => Hash::make(getenv('ROLLBACK_PASSWORD')),
])->save();

$workspace = Workspace::create([
    'name' => 'Rollback Workspace',
    'slug' => 'rollback-workspace',
    'owner_id' => $owner->id,
    'governance_preset' => 'team',
]);
$workspace->members()->attach($owner, ['id' => (string) Str::uuid(), 'role' => 'owner']);

$blank = new Document;
$blank->forceFill([
    'id' => (string) Str::uuid(),
    'workspace_id' => $workspace->id,
    'author_id' => $owner->id,
    'title' => 'Offline indexing fixture',
    'content' => ' ',
    'content_format' => 'markdown',
])->save();

app(EventLog::class)->record($workspace->id, 'rollback.fixture', 'internal', [
    'type' => 'human',
    'id' => $owner->id,
]);

echo json_encode(['workspace' => $workspace->id, 'blank_document' => $blank->id], JSON_THROW_ON_ERROR);
