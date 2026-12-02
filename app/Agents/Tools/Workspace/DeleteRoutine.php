<?php

namespace App\Agents\Tools\Workspace;

use App\Domain\Routines\Application\ManageRoutines;
use App\Models\Routine;
use App\Models\User;
use Illuminate\Contracts\JsonSchema\JsonSchema;
use Laravel\Ai\Contracts\Tool;
use Laravel\Ai\Tools\Request;

/**
 * Agent tool `delete_routine`: deletes a routine in the current workspace.
 * The tool pipeline gates the trash move. Built-in routines are refused.
 */
class DeleteRoutine implements Tool
{
    public function __construct(private User $agent) {}

    public function description(): string
    {
        return 'Move a routine to trash and stop its schedule.';
    }

    public function handle(Request $request): string
    {
        try {
            $routineId = $request['routineId'] ?? null;
            if (! $routineId) {
                return 'routineId is required.';
            }

            $routine = Routine::forWorkspace()->find($routineId);
            if (! $routine) {
                return "Routine not found: {$routineId}";
            }
            if ($routine->isBuiltin()) {
                return 'Built-in routines are managed by OpenCompany and cannot be deleted.';
            }

            $name = $routine->name;
            app(ManageRoutines::class)->delete($this->agent, $routineId);

            return "Routine moved to trash: {$name}";
        } catch (\Throwable $e) {
            return "Error: {$e->getMessage()}";
        }
    }

    /** @return array<string, mixed> */
    public function schema(JsonSchema $schema): array
    {
        return [
            'routineId' => $schema
                ->string()
                ->description('Routine UUID.')
                ->required(),
        ];
    }
}
