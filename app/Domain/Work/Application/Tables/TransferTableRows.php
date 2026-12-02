<?php

namespace App\Domain\Work\Application\Tables;

use App\Models\DataTable;
use Generator;
use Illuminate\Http\UploadedFile;
use Illuminate\Validation\ValidationException;
use JsonException;

/**
 * CSV and JSON conversion for a resolved table. The caller owns authorization
 * and the HTTP download response. Import writes share ManageTables' transaction.
 */
final class TransferTableRows
{
    /**
     * Yield cell maps without writing any records. Invalid input aborts the caller's batch.
     *
     * @return Generator<int, array<string, mixed>>
     */
    public function read(DataTable $table, UploadedFile $file, string $format): Generator
    {
        if ($format === 'json') {
            try {
                $decoded = json_decode($file->get(), true, flags: JSON_THROW_ON_ERROR);
            } catch (JsonException) {
                throw ValidationException::withMessages(['file' => 'The file must contain valid JSON.']);
            }

            $rows = $decoded['rows'] ?? $decoded;
            if (! is_array($rows) || ! array_is_list($rows)) {
                throw ValidationException::withMessages(['file' => 'The file must contain a list of rows.']);
            }

            foreach ($rows as $row) {
                $cells = $row['data'] ?? $row;
                if (! is_array($cells)) {
                    throw ValidationException::withMessages(['file' => 'Every row must contain a cell map.']);
                }
                yield $cells;
            }

            return;
        }

        $stream = fopen($file->getRealPath(), 'r');
        if ($stream === false) {
            throw ValidationException::withMessages(['file' => 'The file could not be read.']);
        }

        try {
            $headers = fgetcsv($stream, escape: '');
            if ($headers === false) {
                return;
            }

            $columns = $table->columns()->pluck('id', 'name');
            while (($row = fgetcsv($stream, escape: '')) !== false) {
                if ($row === [null]) {
                    continue;
                }

                $data = [];
                foreach ($headers as $index => $name) {
                    if ($columns->has($name)) {
                        $data[$columns[$name]] = $row[$index] ?? null;
                    }
                }
                yield $data;
            }
        } finally {
            fclose($stream);
        }
    }

    /**
     * Stream the JSON export without loading all rows into memory. The adapter
     * supplies its public field projections so the service is transport-neutral.
     */
    public function writeJson(DataTable $table, callable $tableFields, callable $columnFields, callable $rowFields): void
    {
        $header = json_encode([
            'table' => $tableFields(),
            'columns' => $columnFields($table->columns()->get()),
        ], JSON_THROW_ON_ERROR);
        echo substr($header, 0, -1).',"rows":[';
        $separator = '';
        foreach ($table->rows()->lazyById() as $row) {
            echo $separator.json_encode($rowFields($row), JSON_THROW_ON_ERROR);
            $separator = ',';
        }
        echo ']}';
    }

    /** Stream CSV without loading every row. JSON-valued cells use their JSON representation. */
    public function writeCsv(DataTable $table): void
    {
        $columns = $table->columns()->get();
        $stream = fopen('php://output', 'w');
        try {
            fputcsv($stream, $columns->pluck('name')->all(), escape: '');
            foreach ($table->rows()->lazyById() as $row) {
                $cells = $row->data ?? [];
                fputcsv($stream, $columns->map(static function ($column) use ($cells) {
                    $value = $cells[$column->id] ?? '';

                    return is_array($value) || is_bool($value) ? json_encode($value, JSON_THROW_ON_ERROR) : $value;
                })->all(), escape: '');
            }
        } finally {
            fclose($stream);
        }
    }
}
