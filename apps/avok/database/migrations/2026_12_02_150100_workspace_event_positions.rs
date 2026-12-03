//! Assign durable cursor state and forward-migrate existing PHP event rows.

use laravel::db::AnyTransaction;

/// Backfill a deterministic order for historical entries from before positions
/// existed. New positions are allocated only by the transaction that appends.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE public.workspace_event_logs (
            workspace_id uuid PRIMARY KEY REFERENCES public.workspaces(id) ON DELETE CASCADE,
            namespace uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
            position bigint NOT NULL DEFAULT 0,
            retention_floor bigint NOT NULL DEFAULT 0,
            CHECK (retention_floor >= 0 AND retention_floor <= position)
         );
         ALTER TABLE public.workspace_events
            ALTER COLUMN type TYPE varchar(128),
            ALTER COLUMN source TYPE varchar(128),
            ALTER COLUMN occurred_at TYPE timestamp(6) without time zone,
            ALTER COLUMN recorded_at TYPE timestamp(6) without time zone,
            ALTER COLUMN depth TYPE bigint,
            ADD COLUMN position bigint,
            ADD COLUMN route jsonb,
            ADD COLUMN audience jsonb,
            ADD COLUMN public_payload jsonb;
         WITH positions AS (
            SELECT id, row_number() OVER (PARTITION BY workspace_id ORDER BY recorded_at, id) AS position
            FROM public.workspace_events
         )
         UPDATE public.workspace_events AS event SET position = positions.position
         FROM positions WHERE event.id = positions.id;
         ALTER TABLE public.workspace_events ALTER COLUMN position SET NOT NULL,
            ADD CONSTRAINT workspace_event_positive_position CHECK (position > 0),
            ADD CONSTRAINT workspace_event_unique_position UNIQUE (workspace_id, position);
         INSERT INTO public.workspace_event_logs (workspace_id, position)
         SELECT workspace.id, coalesce(max(event.position), 0)
         FROM public.workspaces AS workspace
         LEFT JOIN public.workspace_events AS event ON event.workspace_id = workspace.id
         GROUP BY workspace.id;
         CREATE FUNCTION public.initialize_workspace_event_log() RETURNS trigger
         LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
         BEGIN
           INSERT INTO public.workspace_event_logs (workspace_id) VALUES (NEW.id);
           RETURN NEW;
         END;
         $$;
         CREATE TRIGGER initialize_workspace_event_log AFTER INSERT ON public.workspaces
         FOR EACH ROW EXECUTE FUNCTION public.initialize_workspace_event_log();
         CREATE FUNCTION public.reject_workspace_event_update() RETURNS trigger
         LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
         BEGIN
           RAISE EXCEPTION 'Workspace event log entries are immutable';
         END;
         $$;
         CREATE TRIGGER reject_workspace_event_update BEFORE UPDATE ON public.workspace_events
         FOR EACH ROW EXECUTE FUNCTION public.reject_workspace_event_update();",
    )
    .unprepared()
    .await?;
    Ok(())
}
