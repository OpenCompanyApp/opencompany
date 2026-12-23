//! Console commands, one file each, and the schedule that runs them.

mod e2e_seed;
mod purge_expired_files;
mod purge_expired_routines;
mod purge_expired_tables;
mod reconcile_agent_runs;
mod reconcile_telegram;
mod refresh_mcp_tools;
mod tick_routines;
mod verify_email;

use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    for command in [
        "agent-runs:reconcile",
        "routines:tick",
        "telegram:reconcile",
    ] {
        schedule
            .command(command)
            .every_minute()
            .without_overlapping();
    }

    schedule
        .command("mcp:refresh-tools")
        .hourly()
        .without_overlapping();

    for command in [
        "files:purge-expired",
        "routines:purge-expired",
        "tables:purge-expired",
    ] {
        schedule.command(command).daily().without_overlapping();
    }
}
