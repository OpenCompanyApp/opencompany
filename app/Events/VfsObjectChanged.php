<?php

namespace App\Events;

use App\Domain\Vfs\Events\VfsEvent;
use Illuminate\Contracts\Events\ShouldDispatchAfterCommit;
use Illuminate\Foundation\Events\Dispatchable;

/**
 * Internal signal for committed VFS writes. The durable workspace event log
 * owns the public delivery contract and its separate authorization rules.
 */
class VfsObjectChanged implements ShouldDispatchAfterCommit
{
    use Dispatchable;

    public function __construct(
        public readonly string $workspaceId,
        public readonly string $type,
        public readonly string $operation,
        public readonly ?string $canonicalPath,
        public readonly ?string $backendType,
        public readonly ?string $backendId,
        public readonly ?string $version,
        public readonly ?string $actorId,
        public readonly string $occurredAt,
    ) {}

    public static function fromEvent(VfsEvent $event): self
    {
        return new self(
            workspaceId: $event->workspaceId,
            type: $event->type,
            operation: $event->operation,
            // Only by-id canonical paths are safe to broadcast; a friendly
            // path would leak titles to members who cannot read the object.
            canonicalPath: is_string($event->canonicalPath) && str_contains($event->canonicalPath, '/by-id/') ? $event->canonicalPath : null,
            backendType: $event->backendType,
            backendId: $event->backendId,
            version: $event->afterVersion,
            actorId: $event->actorId,
            occurredAt: $event->occurredAt->toIso8601ZuluString('microsecond'),
        );
    }
}
