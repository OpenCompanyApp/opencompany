//! Browser sessions. PHP's session rows have another format, so Avok keeps its own table.

use laravel::config::{self, Env, session::Session};

#[config::section]
fn session(env: &Env) -> Session {
    Session {
        table: "web_sessions".into(),
        http_only: true,
        ..Session::from_env(env)
    }
}
