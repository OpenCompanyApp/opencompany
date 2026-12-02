<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Concerns\HasUuids;
use Illuminate\Database\Eloquent\Factories\Factory;
use Illuminate\Database\Eloquent\Factories\HasFactory;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

/**
 * A table-owned saved view. The optional JSON fields contain display rules
 * and reference the owning table's columns by ID.
 *
 * @property list<array<string, mixed>>|null $filters
 * @property list<array<string, mixed>>|null $sorts
 * @property list<string>|null $hidden_columns
 * @property array<string, mixed>|null $config
 */
class DataTableView extends Model
{
    /** @use HasFactory<Factory<self>> */
    use HasFactory, HasUuids;

    protected $fillable = [
        'table_id',
        'name',
        'type',
        'filters',
        'sorts',
        'hidden_columns',
        'config',
    ];

    protected function casts(): array
    {
        return [
            'filters' => 'array',
            'sorts' => 'array',
            'hidden_columns' => 'array',
            'config' => 'array',
        ];
    }

    /** @return BelongsTo<DataTable, $this> */
    public function table(): BelongsTo
    {
        return $this->belongsTo(DataTable::class, 'table_id');
    }
}
