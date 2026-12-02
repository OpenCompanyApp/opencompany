<?php

namespace App\Http\Controllers\Api;

use App\Domain\Docs\Application\Documents;
use App\Http\Controllers\Controller;
use App\Models\Document;
use App\Models\DocumentVersion;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Http\Request;

/** Legacy document version history and restore over the shared document service. */
class DocumentVersionController extends Controller
{
    public function __construct(private readonly Documents $documents) {}

    /** @return Collection<int, DocumentVersion> */
    public function index(Request $request, string $documentId): Collection
    {
        return $this->documents->authorized($request->user(), $documentId)->versions()->with('author')->orderByDesc('version_number')->get();
    }

    public function restore(Request $request, string $documentId, string $versionId): Document
    {
        return $this->documents->restoreVersion($request->user(), $documentId, $versionId)->load(['author', 'permissions.user']);
    }
}
