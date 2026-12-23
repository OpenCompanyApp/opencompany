//! Queued jobs. PHP's jobs have another format, so Avok keeps its own tables.

use laravel::config::{
    self, Env,
    queue::{DatabaseFailedJobs, DatabaseQueue, Queue},
};

#[config::section]
fn queue(env: &Env) -> Queue {
    let mut queue = Queue::from_env(env);
    queue.add_connection("database", DatabaseQueue::from_env(env).table("web_jobs"));
    queue.failed = DatabaseFailedJobs::from_env(env)
        .table("web_failed_jobs")
        .into();
    queue.batches = queue
        .batches
        .table("web_job_batches")
        .jobs_table("web_job_batch_jobs");
    queue
}
