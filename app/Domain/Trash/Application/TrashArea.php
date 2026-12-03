<?php

namespace App\Domain\Trash\Application;

/** Live collections that support a reversible v1 DELETE. */
enum TrashArea: string
{
    case Documents = 'documents';
    case Files = 'files';
    case Tables = 'tables';
    case TableRows = 'table_rows';
    case ListItems = 'list_items';
    case Routines = 'routines';

    public function subjectType(): string
    {
        return match ($this) {
            self::Documents => 'document',
            self::Files => 'file',
            self::Tables => 'table',
            self::TableRows => 'table_row',
            self::ListItems => 'list_item',
            self::Routines => 'routine',
        };
    }
}
