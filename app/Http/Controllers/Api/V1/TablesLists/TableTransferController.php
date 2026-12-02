<?php

namespace App\Http\Controllers\Api\V1\TablesLists;

use App\Domain\Files\Application\RedeemDownloadGrant;
use App\Domain\Work\Application\Tables\ManageTables;
use App\Domain\Work\Application\Tables\TransferTableRows;
use App\Http\Api\V1\IdempotentReplay;
use App\Http\Requests\V1\TablesLists\ExportRequest;
use App\Http\Requests\V1\TablesLists\ImportRequest;
use App\Http\Resources\V1\TablesLists\ColumnResource;
use App\Http\Resources\V1\DownloadGrantResource;
use App\Http\Resources\V1\TablesLists\ImportResultResource;
use App\Http\Resources\V1\TablesLists\RowResource;
use App\Http\Resources\V1\TablesLists\TableResource;
use App\Models\DataTable;
use Illuminate\Http\JsonResponse;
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
        return DownloadGrantResource::issue('api.v1.table-export.signed', $request->actor(), [
            'workspace' => $record->workspace_id,
            'table' => $record->id,
            'format' => $request->validated('format'),
        ]);
    }

    /** The signature authorizes redemption; recheck issuer access in case it was revoked. */
    public function redeem(ExportRequest $request, string $workspace, string $table, TransferTableRows $transfer, RedeemDownloadGrant $grants): StreamedResponse
    {
        [$tenant] = $grants->issuer($workspace, $request->string('actor')->toString());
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

            $transfer->writeJson(
                $table,
                fn () => (new TableResource($table))->resolve($request),
                fn ($columns) => ColumnResource::collection($columns)->resolve($request),
                fn ($row) => (new RowResource($row))->resolve($request),
            );
        }, $name.'.'.$format, ['Content-Type' => $mediaType, 'Cache-Control' => 'private, no-store', 'Referrer-Policy' => 'no-referrer']);
    }
}
