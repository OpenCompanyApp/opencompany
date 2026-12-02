<?php

namespace Tests\Feature\Api\V1;

use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Routing\Middleware\ThrottleRequests;
use Illuminate\Support\Str;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Exercises the viewer guard at every unsafe workspace content operation in the contract. */
class ViewerWriteGuardTest extends TestCase
{
    use AssertsOpenApi;
    use RefreshDatabase;

    public function test_viewer_cannot_execute_other_unsafe_workspace_operations(): void
    {
        $viewer = User::factory()->create();
        $this->actingAs($viewer);
        $this->workspace->members()->updateExistingPivot($viewer->id, ['role' => 'viewer']);
        $this->withoutMiddleware(ThrottleRequests::class);

        // These pre-existing POST operations issue read capabilities and apply resource read policy.
        $downloadGrants = [
            'createChatAttachmentDownloadUrl',
            'createDocumentAttachmentDownloadUrl',
            'createWorkspaceFileDownloadUrl',
            'issueTableExportDownloadUrl',
        ];
        $routeValues = [
            'workspace' => $this->workspace->id,
            'alias' => 'fixture',
            'command' => 'pause-agents',
            'kind' => 'memory',
            'scope' => 'channels',
        ];
        $id = (string) Str::uuid();
        foreach ($this->openApi()->paths as $path => $operations) {
            if (! str_starts_with($path, '/workspaces/{workspace}/')) {
                continue;
            }

            // Use syntactically valid route parameters. The guard must run before
            // resource lookup or body validation even for absent resources.
            $url = '/api/v1'.preg_replace_callback('/\{([^}]+)\}/', fn (array $match): string => $routeValues[$match[1]] ?? $id, $path);
            foreach (['post', 'put', 'patch', 'delete'] as $method) {
                $operation = $operations->{$method} ?? null;
                if ($operation === null || ($operation->{'x-implementation'} ?? null) === 'avok'
                    || ($operation->{'x-viewer-allowed'} ?? false) === true
                    || in_array($operation->operationId, $downloadGrants, true)) {
                    continue;
                }

                $response = $this->json(strtoupper($method), $url);
                $this->assertSame(403, $response->status(), strtoupper($method).' '.$path.' must reject viewers');
                $response->assertJsonPath('code', 'role_read_only');
            }
        }
    }
}
