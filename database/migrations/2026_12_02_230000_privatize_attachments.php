<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Filesystem\FilesystemAdapter;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Storage;

return new class extends Migration
{
    // Filesystem changes cannot roll back with SQL. Each row is safe to retry
    // after either the blob move or the metadata update.
    public $withinTransaction = false;

    public function up(): void
    {
        $public = Storage::disk('public');
        $local = Storage::disk('local');
        $private = Storage::disk('attachments');

        $documents = DB::table('document_attachments as a')->join('documents as d', 'd.id', '=', 'a.document_id')
            ->select('a.id', 'a.url', 'a.filename', 'd.workspace_id');
        $messages = DB::table('message_attachments as a')->leftJoin('messages as m', 'm.id', '=', 'a.message_id')
            ->join('channels as c', fn ($join) => $join->on('c.id', '=', DB::raw('coalesce(m.channel_id, a.channel_id)')))
            ->select('a.id', 'a.url', 'a.filename', 'c.workspace_id');

        foreach ([
            ['document_attachments', 'document-attachments', $documents],
            ['message_attachments', 'message-attachments', $messages],
        ] as [$table, $namespace, $query]) {
            $query->chunkById(200, function ($rows) use ($table, $namespace, $public, $local, $private): void {
                foreach ($rows as $row) {
                    if ($row->filename !== basename($row->filename) || in_array($row->filename, ['', '.', '..'], true)
                        || str_contains($row->filename, '\\')) {
                        continue;
                    }

                    $destination = "{$row->workspace_id}/{$namespace}/{$row->filename}";
                    if ($row->url === '/storage/'.$destination) {
                        $this->move($public, $private, $destination, $destination);
                    } elseif (preg_match('#^/storage/'.$namespace.'/(?:[A-Za-z0-9_-]+/)?[^/\\\\]+$#D', $row->url)
                        && ! in_array(basename($row->url), ['.', '..'], true)) {
                        $this->move($public, $private, substr($row->url, strlen('/storage/')), $destination);
                    } elseif ($table === 'message_attachments' && $row->url === $destination) {
                        $this->move($local, $private, $destination, $destination);
                    } else {
                        // References to existing workspace files keep their own storage.
                        continue;
                    }

                    DB::table($table)->where('id', $row->id)->where('url', $row->url)->update(['url' => $destination]);
                }
            }, 'a.id', 'id');
        }

        // Old staged uploads and deleted records may have left unreferenced
        // bytes behind. Remove static access to the whole namespace.
        foreach (['document-attachments', 'message-attachments'] as $namespace) {
            foreach ([$namespace, ...array_map(fn ($dir) => $dir.'/'.$namespace, $public->directories())] as $directory) {
                foreach ($public->allFiles($directory) as $path) {
                    $this->move($public, $private, $path, 'legacy-orphans/'.$path);
                }
            }
        }
    }

    private function move(FilesystemAdapter $from, FilesystemAdapter $to, string $source, string $destination): void
    {
        // Missing historical blobs remain missing, including seeded metadata.
        if (! $from->exists($source)) {
            return;
        }

        $stream = $from->readStream($source);
        if (! is_resource($stream)) {
            throw new RuntimeException('Could not read an attachment during storage migration.');
        }

        try {
            if (! $to->writeStream($destination, $stream)) {
                throw new RuntimeException('Could not copy an attachment to private storage.');
            }
        } finally {
            fclose($stream);
        }

        if (! $from->delete($source)) {
            throw new RuntimeException('Could not remove the previous attachment blob.');
        }
    }

    public function down(): void
    {
        // A rollback must never make historical attachments public again.
    }
};
