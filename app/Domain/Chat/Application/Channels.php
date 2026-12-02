<?php

namespace App\Domain\Chat\Application;

use App\Domain\Authorization\Application\AuthorizationScopes;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Models\Channel;
use App\Models\ChannelMember;
use App\Models\User;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Str;
use Illuminate\Validation\ValidationException;

/** Owns chat channel visibility and membership changes in the active workspace. */
class Channels
{
    public function __construct(
        private readonly AuthorizationService $authorization,
        private readonly AuthorizationScopes $scopes,
    ) {}

    /** @return Builder<Channel> */
    public function readable(User $actor, ?string $type = null, ?string $provider = null): Builder
    {
        return $this->scopes->readableChannels($actor, workspace())
            ->whereNotIn('id', fn ($query) => $query->select('channel_id')->from('routines')->whereNotNull('channel_id'))
            ->when($type !== null, fn ($query) => $query->where('type', $type))
            ->when($provider !== null, fn ($query) => $query->where('external_provider', $provider));
    }

    /** Resolve the workspace boundary before applying the channel decision. */
    public function resolve(User $actor, string $id, string $action = 'channel.read'): Channel
    {
        $channel = Channel::forWorkspace()->findOrFail($id);
        $this->authorization->authorize($actor, $action, $channel);

        return $channel;
    }

    /** @return Builder<User> */
    public function participants(): Builder
    {
        $workspaceId = workspace()->id;

        return User::query()->where(function ($query) use ($workspaceId): void {
            $query->where(fn ($agents) => $agents->where('type', 'agent')->where('workspace_id', $workspaceId))
                ->orWhere(fn ($humans) => $humans->where('type', 'human')
                    ->whereHas('workspaces', fn ($membership) => $membership->where('workspaces.id', $workspaceId)));
        });
    }

    /**
     * Create a channel and all initial memberships together. The actor is
     * always the channel administrator, regardless of the initial member list.
     *
     * @param  list<string>  $memberIds
     */
    public function create(User $actor, string $name, string $type, ?string $description, array $memberIds, bool $concealForeign = true): Channel
    {
        $memberIds = $this->authorizeCreation($actor, $memberIds, $concealForeign);

        return DB::transaction(function () use ($actor, $name, $type, $description, $memberIds): Channel {
            $channel = Channel::create([
                'id' => Str::uuid()->toString(),
                'workspace_id' => workspace()->id,
                'name' => $name,
                'type' => $type,
                'description' => $description,
                'creator_id' => $actor->id,
            ]);

            $channel->members()->create(['user_id' => $actor->id, 'role' => 'admin']);
            foreach ($memberIds as $memberId) {
                $channel->members()->create(['user_id' => $memberId, 'role' => 'member']);
            }

            return $channel;
        });
    }

    /**
     * Authorize channel creation and verify proposed members before replay.
     *
     * @param  list<string>  $memberIds
     * @return list<string>
     */
    public function authorizeCreation(User $actor, array $memberIds, bool $concealForeign = true): array
    {
        $this->authorization->authorize($actor, 'channel.create', workspace());
        $memberIds = array_values(array_unique(array_diff($memberIds, [(string) $actor->id])));
        if ($this->participants()->whereKey($memberIds)->count() !== count($memberIds)) {
            abort_if($concealForeign, 404);
            throw ValidationException::withMessages(['memberIds' => 'Every member must belong to this workspace.']);
        }

        return $memberIds;
    }

    /** Public self-join and administrator invitations use distinct policy decisions. */
    public function addMember(User $actor, Channel $channel, string $participant, bool $concealForeign = true): ChannelMember
    {
        if ($participant === (string) $actor->id) {
            $this->authorization->authorize($actor, 'channel.join', $channel);
        } else {
            $inWorkspace = $this->participants()->whereKey($participant)->exists();
            abort_if($concealForeign && ! $inWorkspace, 404);
            $this->authorization->authorize($actor, 'channel.manage_members', $channel, [
                'target_in_workspace' => $inWorkspace,
                'target_user_id' => $participant,
            ]);
        }

        return $channel->members()->firstOrCreate(['user_id' => $participant], ['role' => 'member']);
    }

    /** Fixed DM participants are protected by both membership mutation policies. */
    public function removeMember(User $actor, Channel $channel, string $participant): void
    {
        $this->authorization->authorize(
            $actor,
            $participant === (string) $actor->id ? 'channel.leave' : 'channel.manage_members',
            $channel,
            ['target_user_id' => $participant],
        );
        $channel->members()->where('user_id', $participant)->delete();
    }

    /** Updates only the caller's existing membership read marker. */
    public function markRead(User $actor, Channel $channel): void
    {
        $channel->members()->where('user_id', $actor->id)->update(['last_read_at' => now()]);
    }
}
