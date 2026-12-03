//! Typed environment configuration for the application and its framework services.

pub(crate) mod code;
pub mod database;
pub mod files;
pub(crate) mod runtime_ai;
pub mod vault;
pub(crate) mod vfs;

use laravel::config::{
    Config, Env,
    cache::{Cache, DatabaseStore},
    mail::Mail,
    queue::{DatabaseFailedJobs, DatabaseQueue, Queue},
    session::Session,
};

/// Runtime table names stay fixed to the tables created by the baseline. PHP's
/// jobs, session data and cache entries have different representations.
pub(crate) fn apply(config: &mut Config, env: &Env) {
    use laravel::config::filesystems::LocalDisk;
    // Keep historical bytes readable by authorized adapters without exposing
    // either attachment namespace through Laravel's generic storage mounts.
    config
        .filesystems
        .add_disk("public", LocalDisk::new("storage/app/public"));
    config
        .filesystems
        .add_disk("local", LocalDisk::new("storage/app/private"));
    config
        .filesystems
        .add_disk("attachments", LocalDisk::new("storage/app/attachments"));

    config.session = Session {
        table: "web_sessions".into(),
        http_only: true,
        ..Session::from_env(env)
    };

    let mut cache = Cache::from_env(env);
    let mut store = DatabaseStore::from_env(env);
    store.table = "web_cache".into();
    store.lock_table = "web_cache_locks".into();
    cache.add_store("database", store);
    config.cache = cache;

    let mut queue = Queue::from_env(env);
    queue.add_connection("database", DatabaseQueue::from_env(env).table("web_jobs"));
    queue.failed = DatabaseFailedJobs::from_env(env)
        .table("web_failed_jobs")
        .into();
    queue.batches = queue
        .batches
        .table("web_job_batches")
        .jobs_table("web_job_batch_jobs");
    config.queue = queue;

    let mut mail = Mail::from_env(env);
    // Shared dotenv files can select SMTP for PHP. The Rust skeleton uses log mail.
    mail.default = env.get("AVOK_MAIL_MAILER").unwrap_or_else(|| "log".into());
    config.mail = mail;

    // This skeleton registers no workflows and never writes to the native
    // workflow tables until a domain adopts and migrates them.
    config.workflow.default = "memory".into();
}
