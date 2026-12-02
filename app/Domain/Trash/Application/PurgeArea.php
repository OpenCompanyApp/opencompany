<?php

namespace App\Domain\Trash\Application;

/** The API collections whose definition or file trash can be permanently removed. */
enum PurgeArea: string
{
    case Files = 'files';
    case Tables = 'tables';
    case Routines = 'routines';

    public function subjectType(): string
    {
        return match ($this) {
            self::Files => 'file',
            self::Tables => 'table',
            self::Routines => 'routine',
        };
    }
}
