<?php

namespace App\Http\Controllers\Api\V1\Agents;

use App\Domain\Agents\Application\ManageWorkspaceAgent;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Knowledge\Application\ReadAgentPromptDocuments;
use App\Domain\Knowledge\Application\UpdateAgentIdentityFile;
use App\Events\AgentChanged;
use App\Http\Requests\V1\Agents\UpdateIdentityFileRequest;
use App\Http\Requests\V1\EmptyRequest;
use App\Http\Resources\V1\Agents\IdentityFileResource;
use App\Http\Resources\V1\Agents\IdentityFilesResource;

/** Reads and replaces the prompt documents in a single agent's protected tree. */
class AgentIdentityController
{
    public function __construct(
        private ManageWorkspaceAgent $agents,
        private AuthorizationService $authorization,
        private ReadAgentPromptDocuments $documents,
    ) {}

    /** Return the existing files for the fixed identity, instructions and memory slots. */
    public function index(EmptyRequest $request, string $workspace, string $agent): IdentityFilesResource
    {
        $target = $this->agents->find(workspace(), $agent);
        $this->authorization->authorize($request->actor(), 'agent.read', $target, workspace: workspace());

        return new IdentityFilesResource($this->documents->handle($target)->whereIn('title', [
            'IDENTITY.md', 'INSTRUCTIONS.md', 'MEMORY.md',
        ])->values());
    }

    /** Replace one known prompt document. The file type is part of the authorization context. */
    public function update(
        UpdateIdentityFileRequest $request,
        string $workspace,
        string $agent,
        string $kind,
        UpdateAgentIdentityFile $update,
    ): IdentityFileResource {
        $target = $this->agents->find(workspace(), $agent);
        $type = strtoupper($kind);
        $this->authorization->authorize($request->actor(), 'agent.update_identity', $target, ['file' => $type], workspace: workspace());
        $file = $update->handle($target, $type, $request->validated('content'));
        abort_if($file === null, 404);
        safeBroadcast(new AgentChanged($target), 'agent identity');

        return new IdentityFileResource($file);
    }
}
