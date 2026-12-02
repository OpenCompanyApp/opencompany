<?php

namespace App\Http\Resources\V1;

use App\Models\Workspace;
use Illuminate\Http\Request;

/** Workspace identity and presentation fields used by the SPA switcher. */
class WorkspaceSummaryResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        /** @var Workspace $workspace */
        $workspace = $this->resource;

        return [
            'id' => (string) $workspace->id,
            'name' => $workspace->name,
            'slug' => $workspace->slug,
            'icon' => $workspace->icon,
            'color' => $workspace->color,
        ];
    }
}
