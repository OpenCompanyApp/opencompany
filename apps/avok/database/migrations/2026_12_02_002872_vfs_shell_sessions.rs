//! Store the encrypted virtual shell environment under its owning agent run.

use laravel::db::AnyTransaction;

/// A run's deletion also deletes its environment. Agents never share a row.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE public.vfs_shell_sessions (
            run_id uuid PRIMARY KEY REFERENCES public.agent_runs(id) ON DELETE CASCADE,
            agent_id varchar(255) NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
            ciphertext text NOT NULL
        )",
    )
    .unprepared()
    .await?;
    Ok(())
}
