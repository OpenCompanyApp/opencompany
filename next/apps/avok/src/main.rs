//! Process entry point. Validate the database source before building Laravel.

use std::process::ExitCode;

fn main() -> ExitCode {
    match app::app::configure(laravel::config::Env::from_process()) {
        Ok(builder) => builder.run(),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
