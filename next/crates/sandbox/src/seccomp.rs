//! Linux syscall filter for the sandboxed child.
//!
//! The filter is an allowlist: every syscall the child may need is listed in
//! [`UNCONDITIONAL`] or [`conditional`] and everything else fails with `EPERM`. An
//! allowlist is used because a denylist has to enumerate every way to open, connect,
//! execute or write, and one forgotten alias is a hole; here a forgotten *need* is a
//! visible `EPERM` that a test catches. Where a syscall is only needed for one purpose,
//! its arguments are pinned to that purpose: reads only from stdin, writes only to the
//! protocol and diagnostics pipes, `mmap` only for anonymous memory, `tgkill` only
//! against the child itself.
//!
//! What this buys, beyond the memory and CPU limits:
//!
//! - no filesystem access: no `open*`, `creat`, `truncate*`, `unlink*`, `rename*`,
//!   `mkdir*`, `link*`, `chmod*`, `chown*` or `mknod*`, so a parser can neither read
//!   company files nor leave anything behind;
//! - no network: no `socket*`, `connect`, `bind`, `listen`, `accept*` or `sendto`;
//! - no processes: no `execve*`, `fork`, `vfork`, `clone*`, so hostile input cannot start
//!   a shell. Trusted thread-enabled payloads can use only pthread's exact shared-
//!   process flags. No signal to any other process (`kill` is refused and `tgkill` is
//!   limited to the child's own process, which is what `abort` uses);
//! - no `ptrace`, `process_vm_*`, `mount`, `setuid`/`setgid`, `bpf`, `perf_event_open`,
//!   `userfaultfd`, `keyctl`, `io_uring_*` or module loading.
//!
//! The filter is installed for all threads of the child (`SECCOMP_FILTER_FLAG_TSYNC`) so
//! the wall-clock watchdog is covered too, and it is verified after installation by
//! attempting one `open`: a filter that did not take effect is a failed isolation, not a
//! warning. Unknown syscalls fail with `EPERM` rather than killing the process, so a libc
//! or toolchain update that starts using a new benign syscall degrades into a visible
//! error instead of an opaque `SIGSYS` crash.

use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch,
};
use std::collections::BTreeMap;
use std::io;

/// Syscalls the child may make on any argument once the filter is in force. Every entry
/// is justified here; add one only with a failing test that shows the need.
pub(crate) const UNCONDITIONAL: &[i64] = &[
    libc::SYS_close,
    // The allocator: Rust's system allocator is glibc malloc, which grows the heap with
    // brk and serves large or many allocations with mmap, mremap and madvise.
    libc::SYS_brk,
    libc::SYS_munmap,
    libc::SYS_mprotect,
    libc::SYS_mremap,
    libc::SYS_madvise,
    // std's once-cells and mutexes wake waiters with futex; HashMap seeds with getrandom.
    libc::SYS_futex,
    libc::SYS_getrandom,
    // Time: the watchdog thread sleeps with clock_nanosleep; nanosleep for other libcs.
    libc::SYS_clock_nanosleep,
    libc::SYS_nanosleep,
    libc::SYS_clock_gettime,
    libc::SYS_sched_yield,
    // Thread start-up bookkeeping. The wall-clock watchdog thread is created before
    // the filter is installed, but glibc finishes registering a new thread (rseq, the
    // robust list) in that thread, which may run after the filter is in force; a
    // refused registration is fatal to glibc.
    libc::SYS_rseq,
    libc::SYS_set_robust_list,
    // Identity and termination. abort() raises SIGABRT through tgkill after resetting
    // the handler and unblocking the signal; tgkill itself is restricted below.
    libc::SYS_getpid,
    libc::SYS_gettid,
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_rt_sigreturn,
    libc::SYS_exit,
    libc::SYS_exit_group,
];

/// `MAP_ANONYMOUS` as the filter compares it: a bit in the flags argument of `mmap`.
const ANONYMOUS: u64 = libc::MAP_ANONYMOUS as u64;

/// Filter-building failures carry no errno; their text is all there is to report.
fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

/// Syscalls that are allowed only when their arguments match a rule. Each entry is a
/// syscall number and the rules, any of which may match.
pub(crate) fn conditional(self_pid: i32) -> io::Result<Vec<(i64, Vec<SeccompRule>)>> {
    let dword = |arg: u8, value: u64| {
        SeccompCondition::new(arg, SeccompCmpArgLen::Dword, SeccompCmpOp::Eq, value)
            .map_err(invalid)
    };
    let rule = |conditions: Vec<SeccompCondition>| SeccompRule::new(conditions).map_err(invalid);
    let own_pid = u64::try_from(self_pid).map_err(|_| io::Error::other("invalid process id"))?;
    // The first argument is the file descriptor or, for tgkill, the target thread group.
    // Comparing the low dword is right on both supported architectures.
    Ok(vec![
        // The input frame arrives on stdin and nothing else is ever read.
        (libc::SYS_read, vec![rule(vec![dword(0, 0)?])?]),
        // stdout carries the response frame, stderr the diagnostics.
        (
            libc::SYS_write,
            vec![rule(vec![dword(0, 1)?])?, rule(vec![dword(0, 2)?])?],
        ),
        // libc's own fatal-error path (`__libc_message`) writes with writev.
        (libc::SYS_writev, vec![rule(vec![dword(0, 2)?])?]),
        (
            libc::SYS_mmap,
            // The fourth argument is the flags: only anonymous memory, never a file.
            vec![rule(vec![
                SeccompCondition::new(
                    3,
                    SeccompCmpArgLen::Dword,
                    SeccompCmpOp::MaskedEq(ANONYMOUS),
                    ANONYMOUS,
                )
                .map_err(invalid)?,
            ])?],
        ),
        // A compromised parser must not signal the supervisor, which runs under the
        // same uid: only the child's own process may be targeted.
        (libc::SYS_tgkill, vec![rule(vec![dword(0, own_pid)?])?]),
    ])
}

/// Builds the whole rule table. Exposed separately so tests can inspect the table
/// without installing it.
pub(crate) fn rules(self_pid: i32) -> io::Result<BTreeMap<i64, Vec<SeccompRule>>> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = UNCONDITIONAL
        .iter()
        .map(|&syscall| (syscall, Vec::new()))
        .collect();
    for (syscall, conditions) in conditional(self_pid)? {
        rules.insert(syscall, conditions);
    }
    Ok(rules)
}

/// Installs the filter on every thread of the calling process and verifies that it took.
pub(crate) fn install(self_pid: i32, threads: bool) -> io::Result<()> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => TargetArch::x86_64,
        "aarch64" => TargetArch::aarch64,
        other => return Err(io::Error::other(format!("no syscall filter for `{other}`"))),
    };
    let mut allowlist = rules(self_pid)?;
    if threads {
        allow_threads(&mut allowlist, arch)?;
    }
    let filter = SeccompFilter::new(
        allowlist,
        SeccompAction::Errno(libc::EPERM as u32),
        SeccompAction::Allow,
        arch,
    )
    .map_err(invalid)?;
    apply(filter)?;
    verify()
}

/// Allow glibc pthread creation without permitting fork, new namespaces, or
/// a different process group. clone3's flags are behind a pointer that BPF
/// cannot inspect. Install a mandatory ENOSYS filter first so glibc falls
/// back to the inspectable syscall rather than widening the allowlist.
fn allow_threads(
    allowlist: &mut BTreeMap<i64, Vec<SeccompRule>>,
    arch: TargetArch,
) -> io::Result<()> {
    let clone3_guard = SeccompFilter::new(
        BTreeMap::from([(libc::SYS_clone3, Vec::new())]),
        SeccompAction::Allow,
        SeccompAction::Errno(libc::ENOSYS as u32),
        arch,
    )
    .map_err(invalid)?;
    apply(clone3_guard)?;

    let flags = libc::CLONE_VM
        | libc::CLONE_FS
        | libc::CLONE_FILES
        | libc::CLONE_SIGHAND
        | libc::CLONE_THREAD
        | libc::CLONE_SYSVSEM
        | libc::CLONE_SETTLS
        | libc::CLONE_PARENT_SETTID
        | libc::CLONE_CHILD_CLEARTID;
    let condition =
        SeccompCondition::new(0, SeccompCmpArgLen::Qword, SeccompCmpOp::Eq, flags as u64)
            .map_err(invalid)?;
    allowlist.insert(
        libc::SYS_clone,
        vec![SeccompRule::new(vec![condition]).map_err(invalid)?],
    );
    // The guard remains active on all threads and always returns ENOSYS here.
    allowlist.insert(libc::SYS_clone3, Vec::new());
    // Rust installs an alternate signal stack in each new thread.
    allowlist.insert(libc::SYS_sigaltstack, Vec::new());
    Ok(())
}

fn apply(filter: SeccompFilter) -> io::Result<()> {
    let program: BpfProgram = filter.try_into().map_err(invalid)?;
    seccompiler::apply_filter_all_threads(&program).map_err(invalid)
}

/// Fail closed: open the root directory once and require `EPERM`. If this succeeds the
/// filter is not active and the child must not go on to read untrusted input.
fn verify() -> io::Result<()> {
    match std::fs::File::open("/") {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(()),
        // Any other failure means the refusal did not come from the filter.
        Err(error) => Err(io::Error::other(format!(
            "syscall filter is not refusing open: {error}"
        ))),
        Ok(_) => Err(io::Error::other(
            "syscall filter is not active: open succeeded",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Syscalls that must never be allowed. The test pins the promises of the module
    /// documentation as properties of the rule table, so a later "needed for one weird
    /// file" addition cannot silently open a capability.
    const DENIED: &[i64] = &[
        // filesystem
        #[cfg(target_arch = "x86_64")]
        libc::SYS_open,
        libc::SYS_openat,
        libc::SYS_openat2,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_creat,
        libc::SYS_close_range,
        libc::SYS_truncate,
        libc::SYS_ftruncate,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_unlink,
        libc::SYS_unlinkat,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_rename,
        libc::SYS_renameat,
        libc::SYS_renameat2,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_mkdir,
        libc::SYS_mkdirat,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_rmdir,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_link,
        libc::SYS_linkat,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_symlink,
        libc::SYS_symlinkat,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_chmod,
        libc::SYS_fchmod,
        libc::SYS_fchmodat,
        libc::SYS_fchmodat2,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_chown,
        libc::SYS_fchown,
        libc::SYS_fchownat,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_mknod,
        libc::SYS_mknodat,
        libc::SYS_dup,
        libc::SYS_dup2,
        libc::SYS_dup3,
        // network
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_sendto,
        libc::SYS_recvfrom,
        libc::SYS_sendmsg,
        libc::SYS_recvmsg,
        libc::SYS_shutdown,
        // processes and signals to others
        libc::SYS_execve,
        libc::SYS_execveat,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_fork,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_vfork,
        libc::SYS_clone,
        libc::SYS_clone3,
        libc::SYS_kill,
        libc::SYS_tkill,
        // privilege and kernel surfaces
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_setuid,
        libc::SYS_setgid,
        libc::SYS_setns,
        libc::SYS_unshare,
        libc::SYS_setpgid,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_userfaultfd,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_reboot,
        libc::SYS_swapon,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_kexec_load,
        libc::SYS_settimeofday,
        libc::SYS_clock_settime,
        libc::SYS_sethostname,
        libc::SYS_setdomainname,
        libc::SYS_syslog,
        libc::SYS_seccomp,
        libc::SYS_prctl,
    ];

    #[test]
    fn every_denied_syscall_is_absent_from_the_rule_table() {
        let table = rules(4242).unwrap();
        for &syscall in DENIED {
            assert!(
                !table.contains_key(&syscall),
                "syscall {syscall} must not be allowed"
            );
        }
        for &syscall in UNCONDITIONAL {
            assert!(
                table.get(&syscall).is_some_and(Vec::is_empty),
                "syscall {syscall} should be unconditional"
            );
        }
    }

    // The restricted syscalls exist in the table only with conditions, and the
    // conditions are bound to the calling child, so a table cannot be reused for another.
    #[test]
    fn restricted_syscalls_carry_conditions_bound_to_the_child() {
        let table = rules(4242).unwrap();
        for syscall in [
            libc::SYS_read,
            libc::SYS_write,
            libc::SYS_writev,
            libc::SYS_mmap,
        ] {
            assert!(
                !table.get(&syscall).is_some_and(Vec::is_empty),
                "syscall {syscall} must be conditional"
            );
        }
        let tgkill = &table[&libc::SYS_tgkill];
        assert_eq!(tgkill.len(), 1, "exactly one conditional rule");
        let other = rules(7).unwrap();
        assert_ne!(
            format!("{tgkill:?}"),
            format!("{:?}", other[&libc::SYS_tgkill])
        );
        let table_size = table.len();
        assert_eq!(
            table_size,
            UNCONDITIONAL.len() + conditional(4242).unwrap().len(),
            "every allowed syscall is in exactly one list"
        );
    }

    #[test]
    fn filter_compiles_for_the_build_architecture() {
        let filter = SeccompFilter::new(
            rules(i32::try_from(std::process::id()).unwrap()).unwrap(),
            SeccompAction::Errno(libc::EPERM as u32),
            SeccompAction::Allow,
            TargetArch::try_from(std::env::consts::ARCH).unwrap(),
        )
        .unwrap();
        let program: BpfProgram = filter.try_into().unwrap();
        assert!(!program.is_empty());
    }
}
