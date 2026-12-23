//! Outgoing mail.

use laravel::config::{self, Env, mail::Mail};

/// Deliver mail only when an operator explicitly selects a transport.
#[config::section]
fn mail(env: &Env) -> Mail {
    let mut mail = Mail::from_env(env);
    mail.default = env.get("AVOK_MAIL_MAILER").unwrap_or_else(|| "log".into());
    mail
}
