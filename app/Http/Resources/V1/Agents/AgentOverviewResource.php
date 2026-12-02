<?php

namespace App\Http\Resources\V1\Agents;

use App\Http\Resources\V1\ActorResource;
use App\Http\Resources\V1\V1Resource;
use App\Models\Task;
use App\Models\User;
use Illuminate\Http\Request;

/**
 * Projects the workspace-filtered agent read model for the detail view.
 * Task previews, tool decisions and access choices carry only display fields.
 */
class AgentOverviewResource extends V1Resource
{
    /** @return array<string, mixed> */
    public function toArray(Request $request): array
    {
        $detail = $this->resource;
        $policy = $detail['vfsPolicy'];

        return [
            'identity' => [
                ...$detail['identity'],
                'type' => str_replace('-', '_', $detail['identity']['type']),
            ],
            'manager' => $detail['manager'] === null ? null : $this->participant($detail['manager']),
            'direct_reports' => $detail['directReports']->map(fn (User $person) => $this->participant([
                'id' => $person->id,
                'name' => $person->name,
                'type' => $person->type,
                'agentType' => $person->agent_type,
                'avatar' => $person->avatar,
                'status' => $person->status,
            ])),
            'tools' => array_map(static fn (array $tool) => [
                'id' => $tool['id'],
                'name' => $tool['name'],
                'description' => $tool['description'],
                'type' => $tool['type'],
                'icon' => $tool['icon'],
                'app' => $tool['app'],
                'is_integration' => $tool['isIntegration'],
                'enabled' => $tool['enabled'],
                'requires_approval' => $tool['requiresApproval'],
            ], $detail['capabilities']),
            'tool_groups' => array_map(static fn (array $group) => [
                'name' => $group['name'],
                'description' => $group['description'],
                'icon' => $group['icon'],
                'is_integration' => $group['isIntegration'],
                'logo_url' => $group['logo'] ?? null,
            ], $detail['appGroups']),
            'vfs_policy' => [
                'interface_enabled' => $policy['interfaceEnabled'],
                'summary' => $policy['summary'],
                'rows' => $policy['rows'],
            ],
            'grants' => [
                'integration_keys' => array_values($detail['enabledIntegrations']),
                'channel_ids' => $detail['channelPermissions'],
                'document_folder_ids' => $detail['folderPermissions'],
                'file_folder_ids' => $detail['fileFolderPermissions'],
            ],
            'channels' => $detail['agentChannels']->map(fn ($channel) => $channel->only('id', 'name', 'type')),
            'document_folders' => $detail['documentFolders']->map(fn ($folder) => $folder->only('id', 'title')),
            'file_folders' => $this->fileFolders($detail['fileFolders']),
            'task_counts' => [
                'completed' => $detail['stats']['tasksCompleted'],
                'total' => $detail['stats']['totalTasks'],
            ],
            'recent_tasks' => $detail['tasks']->map(fn (Task $task) => [
                'id' => $task->id,
                'title' => $task->title,
                'description' => $task->description,
                'type' => $task->type,
                'status' => $task->status,
                'step_count' => $task->steps->count(),
                'completed_step_count' => $task->steps->where('status', 'completed')->count(),
                'created_at' => self::timestamp($task->created_at),
                'started_at' => self::timestamp($task->started_at),
                'completed_at' => self::timestamp($task->completed_at),
            ]),
        ];
    }

    /**
     * @param  array<string, mixed>  $person
     * @return array<string, mixed>
     */
    private function participant(array $person): array
    {
        return [
            'id' => (string) $person['id'],
            'name' => $person['name'],
            'type' => $person['type'],
            'agent_type' => ActorResource::agentType($person['agentType'] ?? null),
            'avatar_url' => $person['avatar'],
            'status' => $person['status'] ?? null,
        ];
    }

    /**
     * @param  list<array<string, mixed>>  $tree
     * @return list<array<string, mixed>>
     */
    private function fileFolders(array $tree): array
    {
        return array_map(fn (array $folder) => [
            'id' => $folder['id'],
            'name' => $folder['name'],
            'parent_id' => $folder['parentId'],
            'children' => $this->fileFolders($folder['children']),
        ], $tree);
    }
}
