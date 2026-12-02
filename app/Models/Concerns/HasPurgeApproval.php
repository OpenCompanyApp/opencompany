<?php

namespace App\Models\Concerns;

use App\Models\ApprovalRequest;
use Illuminate\Database\Eloquent\Relations\BelongsTo;

/**
 * Links a trash entry to the approval for its current deletion.
 *
 * @property string|null $purge_approval_id
 * @property-read ApprovalRequest|null $purgeApproval
 */
trait HasPurgeApproval
{
    /** @return BelongsTo<ApprovalRequest, $this> */
    public function purgeApproval(): BelongsTo
    {
        return $this->belongsTo(ApprovalRequest::class, 'purge_approval_id')->where('type', 'purge');
    }
}
