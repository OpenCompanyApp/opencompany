<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Work\Application\Tables\ManageTables;
use App\Domain\Work\Application\Tables\TransferTableRows;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\TablesLists\ExportRequest;
use App\Http\Requests\V1\TablesLists\ImportRequest;
use App\Http\Resources\V1\TablesLists\ColumnResource;
use App\Http\Resources\V1\TablesLists\DownloadUrlResource;
use App\Http\Resources\V1\TablesLists\ImportResultResource;
use App\Http\Resources\V1\TablesLists\RowResource;
use App\Http\Resources\V1\TablesLists\TableResource;
use App\Models\DataTable;
use App\Models\User;
use App\Models\Workspace;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\URL;
use Symfony\Component\HttpFoundation\StreamedResponse;

/** Authorizes transfers before opening a file or streaming any workspace data. */
final class TableTransferController extends AreaController
{
    public function download(ExportRequest $request, string $workspace, string $table, TransferTableRows $transfer): StreamedResponse
    {
        $this->authorizeRead($request);

        return $this->stream($request, TableController::find($table), $transfer);
    }

    /** Issue a format-specific capability valid for five minutes. */
    public function downloadUrl(ExportRequest $request, string $workspace, string $table): JsonResponse
    {
        $this->authorizeRead($request);
        $record = TableController::find($table);
        $expires = now()->addMinutes(5);

        return (new DownloadUrlResource([
            'url' => URL::temporarySignedRoute('api.v1.table-export.signed', $expires, [
                'workspace' => $record->workspace_id,
                'table' => $record->id,
                'format' => $request->validated('format'),
                'actor' => $request->actor()->id,
            ]),
            'expires_at' => $expires,
        ]))->response()->header('Cache-Control', 'private, no-store');
    }

    /** The signature authorizes redemption; recheck issuer access in case it was revoked. */
    public function redeem(ExportRequest $request, string $workspace, string $table, TransferTableRows $transfer, AuthorizationService $authorization): StreamedResponse
    {
        $actor = User::query()->findOrFail($request->query('actor'));
        $tenant = Workspace::query()->whereKey($workspace)
            ->whereHas('members', fn ($members) => $members->whereKey($actor->id))->firstOrFail();
        $authorization->authorize($actor, 'workspace.read', $tenant, workspace: $tenant);
        $record = DataTable::query()->where('workspace_id', $tenant->id)->findOrFail($table);

        return $this->stream($request, $record, $transfer);
    }

    public function import(ImportRequest $request, string $workspace, string $table, TransferTableRows $transfer, ManageTables $tables): JsonResponse
    {
        $record = TableController::find($table);

        return app(IdempotentReplay::class)->run($request, function () use ($record, $request, $transfer, $tables): JsonResponse {
            $cells = $transfer->read($record, $request->validated('file'), $request->validated('format'));
            $count = $tables->importRows($record, $cells, (string) $request->actor()->id);

            return (new ImportResultResource(['imported_count' => $count]))->response();
        });
    }

    /** Both access paths emit the same attachment and disable intermediary caching. */
    private function stream(ExportRequest $request, DataTable $table, TransferTableRows $transfer): StreamedResponse
    {
        $format = $request->validated('format');
        $mediaType = $format === 'csv' ? 'text/csv' : 'application/json';
        $name = str_replace(['/', '\\', "\r", "\n"], '_', $table->name);

        return response()->streamDownload(function () use ($request, $table, $format, $transfer): void {
            if ($format === 'csv') {
                $transfer->writeCsv($table);

                return;
            }

            $header = json_encode([
                'table' => (new TableResource($table))->resolve($request),
                'columns' => ColumnResource::collection($table->columns()->get())->resolve($request),
            ], JSON_THROW_ON_ERROR);
            echo substr($header, 0, -1).',"rows":[';
            $separator = '';
            foreach ($table->rows()->lazyById() as $row) {
                echo $separator.json_encode((new RowResource($row))->resolve($request), JSON_THROW_ON_ERROR);
                $separator = ',';
            }
            echo ']}';
        }, $name.'.'.$format, ['Content-Type' => $mediaType, 'Cache-Control' => 'private, no-store', 'Referrer-Policy' => 'no-referrer']);
    }
}
