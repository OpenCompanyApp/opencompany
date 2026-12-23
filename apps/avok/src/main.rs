//! Process entry point. Set the worker stack floor before starting Laravel's runtime.

mod file_worker;

use std::process::{Command, ExitCode};

const MIN_STACK: usize = 8 * 1024 * 1024;

fn main() -> ExitCode {
    if opencompany_sandbox::is_child_invocation() {
        file_worker::run();
    }

    if !std::env::var("RUST_MIN_STACK")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .is_some_and(|size| size >= MIN_STACK)
    {
        return restart_with_stack_floor();
    }

    match app::app::configure(laravel::config::Env::from_process()) {
        Ok(builder) => builder.run(),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Laravel constructs Tokio internally for every CLI command and has no setting for the worker
/// stack. Debug builds of some API requests overflow Tokio's 2 MiB default. Pass the stack floor
/// to a fresh process before Rust or the framework starts workers. On Unix, replacing the process
/// preserves the supervisor's PID and signals.
fn restart_with_stack_floor() -> ExitCode {
    let binary = match std::env::current_exe() {
        Ok(binary) => binary,
        Err(error) => {
            eprintln!("Could not locate the Avok executable: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut command = Command::new(binary);
    command
        .args(std::env::args_os().skip(1))
        .env("RUST_MIN_STACK", MIN_STACK.to_string());

    #[cfg(unix)]
    let error = std::os::unix::process::CommandExt::exec(&mut command);
    #[cfg(not(unix))]
    let error = match command.status() {
        Ok(status) => {
            return status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .map_or(ExitCode::FAILURE, ExitCode::from);
        }
        Err(error) => error,
    };

    eprintln!("Could not start Avok with the worker stack floor: {error}");
    ExitCode::FAILURE
}
