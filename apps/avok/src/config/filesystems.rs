//! Storage disks.

use laravel::config::{
    self, Env,
    filesystems::{Filesystems, LocalDisk},
};

/// Keep historical bytes readable by authorized adapters without exposing either
/// attachment namespace through Laravel's generic storage mounts.
#[config::section]
fn filesystems(env: &Env) -> Filesystems {
    let mut filesystems = Filesystems::from_env(env);
    filesystems.add_disk("public", LocalDisk::new("storage/app/public"));
    filesystems.add_disk("local", LocalDisk::new("storage/app/private"));
    filesystems.add_disk("attachments", LocalDisk::new("storage/app/attachments"));
    filesystems
}
