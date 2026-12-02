<?php

namespace App\Domain\Docs\Application;

use App\Models\Document;
use RuntimeException;

/** The authorized document as read under the write lock, for conflict recovery. */
class DocumentVersionMismatch extends RuntimeException
{
    public function __construct(public readonly Document $document, public readonly bool $missing)
    {
        parent::__construct($missing
            ? 'Content updates must include the document version they are based on.'
            : 'This document changed since you opened it. Reload to see the latest version before saving.');
    }
}
