//! Add durable decisions without changing the legacy single-reviewer write shape.

use laravel::db::AnyTransaction;

/// Defaults keep PHP inserts writable. Single-reviewer PHP updates are
/// projected from their original responder fields when Avok reads them.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        r#"
        ALTER TABLE public.approval_requests
            ADD COLUMN required_approvals integer NOT NULL DEFAULT 1 CHECK (required_approvals > 0),
            ADD COLUMN requires_admin_approval boolean NOT NULL DEFAULT false,
            DROP CONSTRAINT approval_requests_type_check,
            DROP CONSTRAINT approval_requests_status_check;
        ALTER TABLE public.approval_requests
            ADD CONSTRAINT approval_requests_type_check
                CHECK (type IN ('budget', 'action', 'spawn', 'access', 'purge', 'trash')),
            ADD CONSTRAINT approval_requests_status_check
                CHECK (status IN ('pending', 'partially_approved', 'approved', 'rejected', 'expired'));

        -- Open PHP Company purge cards have no recorded decisions. Apply
        -- the Avok quorum at adoption while retaining resolved history.
        UPDATE public.approval_requests AS a SET required_approvals = 2
        FROM public.workspaces AS w
        WHERE a.workspace_id = w.id AND w.governance_preset = 'company'
            AND a.type = 'purge' AND a.status = 'pending';

        CREATE TABLE public.approval_decisions (
            id uuid PRIMARY KEY,
            approval_id varchar(255) NOT NULL REFERENCES public.approval_requests(id) ON DELETE CASCADE,
            actor_id varchar(255) NOT NULL,
            actor jsonb NOT NULL,
            decision varchar(8) NOT NULL CHECK (decision IN ('approved', 'rejected')),
            decided_at timestamp NOT NULL,
            admin boolean NOT NULL,
            UNIQUE (approval_id, actor_id)
        );

        -- An old PHP resolver can continue settling single-reviewer work.
        -- Its direct status update cannot bypass a quorum created in Avok.
        CREATE FUNCTION public.enforce_approval_quorum() RETURNS trigger
        LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
        BEGIN
            IF (OLD.required_approvals > 1 OR OLD.requires_admin_approval) AND NEW.status = 'approved'
                AND OLD.status IS DISTINCT FROM NEW.status
                AND NOT EXISTS (
                    SELECT 1 FROM public.approval_decisions
                    WHERE approval_id = NEW.id AND decision = 'approved'
                    HAVING count(*) >= OLD.required_approvals
                        AND (NOT OLD.requires_admin_approval OR bool_or(admin))
                )
            THEN
                RAISE check_violation USING MESSAGE = 'Approval quorum is incomplete';
            END IF;
            RETURN NEW;
        END;
        $$;
        CREATE TRIGGER enforce_approval_quorum
        BEFORE UPDATE OF status ON public.approval_requests
        FOR EACH ROW EXECUTE FUNCTION public.enforce_approval_quorum();

        -- Preserve the original status and decision snapshot in live receipts.
        WITH snapshots AS (
            SELECT id, status, body::jsonb AS body,
                CASE WHEN status = 202 THEN body::jsonb->'approval' ELSE body::jsonb END AS approval
            FROM public.api_request_replays WHERE status IN (201, 202)
        ), upgrades AS (
            SELECT id, status, body, approval || jsonb_build_object(
                'required_approvals', 1,
                'trash', NULL,
                'decisions', CASE WHEN approval->>'status' IN ('approved', 'rejected')
                          AND approval->'responder'->>'id' IS NOT NULL
                          AND approval->>'responded_at' IS NOT NULL
                    THEN jsonb_build_array(jsonb_build_object(
                        'actor', (approval->'responder') - 'status' - 'agent_type',
                        'decision', approval->'status',
                        'decided_at', approval->'responded_at'
                    ))
                    ELSE '[]'::jsonb END
                ) AS approval
            FROM snapshots WHERE approval ? 'can_resolve' AND approval ? 'purge'
                AND NOT (approval ? 'required_approvals')
        )
        UPDATE public.api_request_replays AS r
        SET body = CASE WHEN u.status = 202 THEN jsonb_set(u.body, '{approval}', u.approval)
                       ELSE u.approval END
        FROM upgrades AS u WHERE r.id = u.id;
        "#,
    )
    .unprepared()
    .await?;
    Ok(())
}
