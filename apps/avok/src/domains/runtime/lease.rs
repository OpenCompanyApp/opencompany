//! Renew a run's lease while its work goes on.

use std::{pin::pin, time::Duration};

use tokio::time;

/// Time between two renewals of a run's lease.
pub(crate) const RENEWAL: Duration = Duration::from_secs(5);

/// Drive `work` to its end and call `renew` after every `period`. Return `None` and drop the
/// work once `renew` reports that the lease is gone.
///
/// The work is polled during a renewal too. A renewal waits for the workspace lock and for a
/// database connection. The work may hold either one, and only gives it back when it can go on.
pub(crate) async fn while_renewed<T, F>(
    period: Duration,
    work: impl Future<Output = T>,
    renew: impl Fn() -> F,
) -> laravel::Result<Option<T>>
where
    F: Future<Output = laravel::Result<bool>>,
{
    let mut work = pin!(work);
    loop {
        tokio::select! {
            biased;
            output = &mut work => return Ok(Some(output)),
            () = time::sleep(period) => {}
        }
        let mut renewal = pin!(renew());
        tokio::select! {
            biased;
            output = &mut work => {
                // Let the renewal end its transaction instead of dropping it halfway. The work is
                // done, so its output counts, and the next step checks the lease again.
                let _ = renewal.await;
                return Ok(Some(output));
            }
            live = &mut renewal => {
                if !live? {
                    return Ok(None);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        future::{pending, ready},
        time::Duration,
    };

    use tokio::{
        sync::{Mutex, Notify},
        time,
    };

    use super::while_renewed;

    const PERIOD: Duration = Duration::from_millis(10);

    /// The lock stands for a workspace transaction. Pausing the work during a renewal would
    /// leave both waiting for each other forever.
    #[tokio::test]
    async fn work_that_holds_the_lock_finishes_during_a_renewal() {
        let lock = Mutex::new(());
        let renewing = Notify::new();
        let work = async {
            let _held = lock.lock().await;
            renewing.notified().await;
            "done"
        };
        let renew = || async {
            renewing.notify_one();
            drop(lock.lock().await);
            Ok(true)
        };
        let output = time::timeout(Duration::from_secs(5), while_renewed(PERIOD, work, renew))
            .await
            .expect("the work and its renewal must not wait for each other")
            .unwrap();
        assert_eq!(output, Some("done"));
    }

    #[tokio::test]
    async fn a_lost_lease_stops_the_work() {
        let renewals = Cell::new(0);
        let renew = || {
            renewals.set(renewals.get() + 1);
            ready(Ok(renewals.get() < 3))
        };
        let output = while_renewed(PERIOD, pending::<()>(), renew).await.unwrap();
        assert_eq!(output, None);
        assert_eq!(renewals.get(), 3);
    }
}
