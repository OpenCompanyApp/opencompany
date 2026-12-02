//! Messenger browser fixtures mirrored from the PHP ChatSeeder.

use laravel::db;

use crate::models::{agents, workspace_scope::WorkspaceScope};

/// Seed the lobby, a direct-message peer, paginated history and one pending
/// approval per Playwright project. Fixed IDs preserve bookmarked URLs and
/// make a second seed safe. Only the testing command can call this module.
pub(super) async fn seed(scope: &WorkspaceScope, owner: &str) -> laravel::Result<()> {
    let workspace = scope.id();
    let peer = "chat-e2e-peer";
    scope
        .serialize(async || {
            let agent = agents::fixture_agent(scope, "Test Agent")
                .await?
                .ok_or_else(|| laravel::Error::msg("Chat fixtures require the base fixture agent."))?;

            db::query!(
                "INSERT INTO public.users
                    (id, name, email, type, email_verified_at, created_at, updated_at)
                 VALUES ({peer}, 'Chat Peer', 'chat-peer@example.test', 'human',
                         TIMESTAMP '2026-01-01', TIMESTAMP '2026-01-01', TIMESTAMP '2026-01-01')
                 ON CONFLICT (id) DO NOTHING"
            )
            .insert()
            .await?;
            db::query!(
                "INSERT INTO public.workspace_members (id, workspace_id, user_id, role)
                 VALUES (gen_random_uuid(), {workspace}, {peer}, 'member')
                 ON CONFLICT (workspace_id, user_id) DO NOTHING"
            )
            .insert()
            .await?;

            for (channel, name, latest) in [
                ("chat-e2e-lobby", "chat-lobby", "2026-01-02 00:00:00"),
                ("chat-e2e-archive", "chat-archive", "2026-01-01 00:00:50"),
            ] {
                db::query!(
                    "INSERT INTO public.channels
                        (id, workspace_id, name, type, creator_id, created_at, updated_at, last_message_at)
                     VALUES ({channel}, {workspace}, {name}, 'public', {owner},
                             TIMESTAMP '2026-01-01', TIMESTAMP '2026-01-01', CAST({latest} AS timestamp))
                     ON CONFLICT (id) DO NOTHING"
                )
                .insert()
                .await?;
                db::query!(
                    "INSERT INTO public.channel_members (id, channel_id, user_id, role, joined_at)
                     SELECT gen_random_uuid(), id, {owner}, 'admin', TIMESTAMP '2026-01-01'
                     FROM public.channels WHERE id = {channel} AND workspace_id = {workspace}
                     ON CONFLICT (channel_id, user_id) DO NOTHING"
                )
                .insert()
                .await?;
            }
            db::query!(
                "INSERT INTO public.messages (id, workspace_id, channel_id, author_id, content, timestamp, created_at)
                 VALUES ('chat-e2e-welcome', {workspace}, 'chat-e2e-lobby', {peer},
                         'Welcome to the chat lobby.', TIMESTAMP '2026-01-02', TIMESTAMP '2026-01-02')
                 ON CONFLICT (id) DO NOTHING"
            )
            .insert()
            .await?;

            // The oldest match must be outside the first 50-message history page.
            db::query!(
                "INSERT INTO public.messages (id, workspace_id, channel_id, author_id, content, timestamp, created_at)
                 SELECT 'chat-e2e-archive-' || n, {workspace}, 'chat-e2e-archive', {peer},
                        CASE n WHEN 0 THEN 'Original archive kickoff' ELSE 'Archive follow-up ' || n END,
                        TIMESTAMP '2026-01-01' + n * INTERVAL '1 second',
                        TIMESTAMP '2026-01-01' + n * INTERVAL '1 second'
                 FROM generate_series(0, 50) AS archive(n)
                 ON CONFLICT (id) DO NOTHING"
            )
            .insert()
            .await?;

            let requester = agent.id;
            db::query!(
                "INSERT INTO public.approval_requests
                    (id, workspace_id, channel_id, requester_id, type, title, description, status, created_at)
                 SELECT fixture.id, {workspace}, 'chat-e2e-lobby', {requester}, 'action',
                        'Review chat request (' || fixture.theme || ')',
                        'Review the next step from this conversation.', 'pending', TIMESTAMP '2026-01-02'
                 FROM (VALUES ('385d2380-8389-40ad-adfe-12ffeaecb478', 'light'),
                              ('febe9cc2-8095-40e6-a159-1ccb4ded1f3a', 'dark')) AS fixture(id, theme)
                 ON CONFLICT (id) DO NOTHING"
            )
            .insert()
            .await?;
            Ok(())
        })
        .await
}
