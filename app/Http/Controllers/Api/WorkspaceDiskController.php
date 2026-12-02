<?php

namespace App\Http\Controllers\Api;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Files\Application\ManageWorkspaceDisks;
use App\Http\Controllers\Controller;
use App\Models\WorkspaceDisk;
use Illuminate\Http\JsonResponse;
use Illuminate\Http\Request;
use Symfony\Component\HttpKernel\Exception\ConflictHttpException;
use Illuminate\Validation\Rule;

/**
 * API for workspace storage backends.
 *
 * Disk config can contain credentials, so responses must use WorkspaceDisk's
 * safe serialization. FileSystemService is responsible for actually building
 * disks from these settings when files are read or written.
 */
class WorkspaceDiskController extends Controller
{
    public function __construct(
        private ManageWorkspaceDisks $disks,
        private AuthorizationService $authorization,
    ) {}

    public function index(): JsonResponse
    {
        $disks = WorkspaceDisk::forWorkspace()
            ->orderByDesc('is_default')
            ->orderBy('name')
            ->get();

        return response()->json([
            'data' => $disks->map(fn (WorkspaceDisk $d) => $d->toSafeArray()),
        ]);
    }

    public function store(Request $request): JsonResponse
    {
        $this->authorization->authorize($request->user(), 'settings.update', workspace());
        $workspaceId = workspace()->id;

        $request->validate([
            'name' => [
                'required', 'string', 'max:255',
                Rule::unique('workspace_disks')->where('workspace_id', $workspaceId),
            ],
            'driver' => 'required|string|in:local,s3,sftp',
            'config' => 'nullable|array',
        ]);

        $disk = $this->disks->create(workspace(), $request->input('name'), $request->input('driver'), $request->input('config'));

        return response()->json($disk->toSafeArray(), 201);
    }

    public function show(string $id): JsonResponse
    {
        $disk = WorkspaceDisk::forWorkspace()->findOrFail($id);

        return response()->json($disk->toSafeArray());
    }

    public function update(Request $request, string $id): JsonResponse
    {
        $disk = WorkspaceDisk::forWorkspace()->findOrFail($id);
        $workspaceId = workspace()->id;

        $request->validate([
            'name' => [
                'sometimes', 'string', 'max:255',
                Rule::unique('workspace_disks')->where('workspace_id', $workspaceId)->ignore($disk->id),
            ],
            'config' => 'sometimes|nullable|array',
            'enabled' => 'sometimes|boolean',
        ]);

        $fields = $request->only(['name', 'config']);
        if ($request->has('enabled')) {
            $fields['enabled'] = $request->boolean('enabled');
        }
        try {
            $this->disks->update($disk, $fields);
        } catch (ConflictHttpException $error) {
            return response()->json(['error' => $error->getMessage()], 422);
        }

        return response()->json($disk->toSafeArray());
    }

    public function destroy(Request $request, string $id): JsonResponse
    {
        $disk = WorkspaceDisk::forWorkspace()->findOrFail($id);
        $this->authorization->authorize($request->user(), 'settings.update', workspace());

        try {
            $this->disks->delete($disk);
        } catch (ConflictHttpException $error) {
            return response()->json(['error' => $error->getMessage()], 422);
        }

        return response()->json(['success' => true]);
    }

    public function test(Request $request, string $id): JsonResponse
    {
        $disk = WorkspaceDisk::forWorkspace()->findOrFail($id);
        $this->authorization->authorize($request->user(), 'settings.update', workspace());

        try {
            $this->disks->testConnection($disk);

            return response()->json([
                'success' => true,
                'message' => 'Connection successful.',
            ]);
        } catch (\Illuminate\Validation\ValidationException $e) {
            return response()->json([
                'success' => false,
                'message' => $e->getMessage(),
            ], 422);
        }
    }

    public function setDefault(Request $request, string $id): JsonResponse
    {
        $disk = WorkspaceDisk::forWorkspace()->findOrFail($id);
        $this->authorization->authorize($request->user(), 'settings.update', workspace());
        try {
            $this->disks->setDefault($disk);
        } catch (ConflictHttpException $error) {
            return response()->json(['error' => $error->getMessage()], 422);
        }

        return response()->json($disk->toSafeArray());
    }
}
