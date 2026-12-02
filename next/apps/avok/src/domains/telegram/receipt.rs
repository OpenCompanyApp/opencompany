//! Persist verified events before acknowledging and route each due batch in
//! one transaction, including logical runtime work and Telegram aliases.

use laravel::{
    queue::{Attempt, Queueable, job},
    str::Uuid,
    time::{Span, Timestamp},
};
use opencompany_channels::Event;

use super::{
    batch, route,
    settings::{ChatAdapterSettings, Connection, StoredSettings},
};
use crate::{
    domains::{events::EventLog, runtime::worker::ProcessAgentRun},
    models::{telegram, workspace_scope::WorkspaceScope},
};

/// Commit the authenticated update batch before publishing queue jobs.
pub(super) async fn accept(
    connection: &Connection,
    events: Vec<Event>,
    window: i64,
) -> laravel::Result<()> {
    let scope = WorkspaceScope::new(connection.workspace);
    let accepted = scope
        .serialize(async || {
            let mut accepted = Vec::new();
            for event in events {
                let key = (window > 0).then(|| batch::key(&event)).flatten();
                let delay = if key.is_some() { window } else { 0 };
                // Database timestamps have second precision. Use a whole second
                // deadline so workers and receipt ordering agree.
                let now = Timestamp::now().as_second();
                let due = Timestamp::from_second(now + delay)?;
                if let Some(id) = telegram::accept(&scope, &connection.id, event, key, due).await? {
                    accepted.push((id, delay));
                }
            }
            Ok(accepted)
        })
        .await?;
    for (id, delay) in accepted {
        let _ = ProcessReceipt {
            workspace: scope.id(),
            id,
        }
        .dispatch()
        .delay(Span::new().seconds(delay))
        .await;
    }
    Ok(())
}

/// Queue pointer to an already verified inbox receipt.
#[derive(Queueable)]
pub(crate) struct ProcessReceipt {
    pub workspace: Uuid,
    pub id: Uuid,
}

#[job(name = "opencompany.telegram.receive", tries = 5, timeout = 45.seconds())]
impl ProcessReceipt {
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        let scope = WorkspaceScope::new(self.workspace);
        let events = laravel::resolve::<EventLog>().await?;
        let result = scope
            .serialize(async || Box::pin(process(&scope, &events, self.id)).await)
            .await;
        let (due, runs) = match result {
            Ok(result) => result,
            Err(_) => {
                let delay = scope
                    .serialize(async || {
                        let Some(row) = telegram::receipt(&scope, self.id)
                            .await?
                            .filter(|row| row.status == "received")
                        else {
                            return Ok(None);
                        };
                        if let Some(due) = row.available_at.filter(|due| *due > Timestamp::now()) {
                            return Ok(Some(
                                (due.as_second() - Timestamp::now().as_second()).max(1),
                            ));
                        }
                        telegram::retry_failure(&scope, &row).await
                    })
                    .await?;
                if let Some(delay) = delay {
                    attempt.release(Span::new().seconds(delay));
                }
                return Ok(());
            }
        };
        if let Some(due) = due {
            attempt.release(
                Span::new().seconds((due.as_second() - Timestamp::now().as_second()).max(1)),
            );
        }
        for run in runs {
            let _ = ProcessAgentRun::publish(&scope, run).await;
        }
        Ok(())
    }
}

async fn process(
    scope: &WorkspaceScope,
    events: &EventLog,
    id: Uuid,
) -> laravel::Result<(Option<Timestamp>, Vec<Uuid>)> {
    let Some(first) = telegram::receipt(scope, id)
        .await?
        .filter(|row| row.status == "received" && row.avok_event.is_some())
    else {
        return Ok((None, Vec::new()));
    };
    let batch = telegram::batch_for(scope, first).await?;
    let Some(head) = batch.first() else {
        return Ok((None, Vec::new()));
    };
    if let Some(due) = head.available_at.filter(|at| *at > Timestamp::now()) {
        return Ok((Some(due), Vec::new()));
    }
    let ids: Vec<_> = batch.iter().map(|row| row.id).collect();
    let mut outcome = route::Outcome {
        state: "ignored",
        runs: Vec::new(),
    };
    if let Some(connection) = StoredSettings
        .connection(scope, &head.integration_setting_id)
        .await?
    {
        let batch = batch
            .into_iter()
            .filter_map(|row| row.avok_event)
            .map(serde_json::from_value)
            .collect::<Result<Vec<Event>, _>>()?;
        // Roll back the entire post on permanent policy denial before settling
        // the receipts. Transient infrastructure errors leave them replayable.
        let routed = crate::models::chat::transaction(|| {
            Box::pin(route::route(scope, events, &connection, &batch))
        })
        .await;
        match routed {
            Ok(result) => outcome = result,
            Err(error) if matches!(error.status().as_u16(), 403 | 404 | 422) => {
                outcome.state = "rejected"
            }
            Err(error) => return Err(error),
        }
    }
    for id in ids {
        telegram::set_receipt_state(scope, id, outcome.state).await?;
    }
    Ok((None, outcome.runs))
}
