//! Compose the same migrations, ingress rules and routes for HTTP, CLI and tests.

use std::error::Error;

use laravel::{
    config::Env,
    foundation::{Application, ApplicationBuilder},
};

use crate::{
    config,
    http::{
        self,
        middleware::{ApiThrottle, Ingress, RefuseLegacyStorage, gateway::Authenticate},
    },
    models::user::Accounts,
    routes, services,
};

laravel::db::migrations!(fn migrations = "database/migrations");

/// Settings an operator may leave out of the environment.
const DEFAULTS: [(&str, &str); 6] = [
    ("APP_NAME", "OpenCompany"),
    ("SESSION_DRIVER", "database"),
    ("SESSION_COOKIE", "avok_session"),
    ("CACHE_STORE", "database"),
    ("QUEUE_CONNECTION", "database"),
    ("FEATURE_STORE", "memory"),
];

/// Validate database and ingress settings before Laravel sees the environment.
/// The framework runs each migration plus its history insert in a single transaction.
pub fn configure(env: Env) -> Result<ApplicationBuilder, Box<dyn Error>> {
    let testing = env
        .get::<String>("APP_ENV")
        .is_some_and(|value| value.eq_ignore_ascii_case("testing"));
    let database = config::database::source(&env, testing)?;
    config::cors::allowed_origins(&env)?;
    let ingress = Ingress::from_env(&env)?;
    let gateway_auth = Authenticate::from_env(&env);
    let api_throttle = ApiThrottle::from_env(&env);
    let services = services::from_env(&env, &database)?;
    let defaults = DEFAULTS.into_iter().filter(|(key, _)| env.get::<String>(key).is_none());

    Ok(Application::configure()
        .with_envs(defaults)
        .with_env("DATABASE_URL", database)
        .with_env("DB_CONNECTION", "pgsql")
        .replace_env(env)
        .with_migrations(migrations())
        .with_services(services)
        .with_auth(|auth, _| {
            auth.session::<Accounts>();
        })
        .with_routing(move |routing, _| {
            routing
                .health("/up")
                .api(move |router| routes::api_v1::register(router, api_throttle))
                .routes(move |router| {
                    routes::gateway::register(router, gateway_auth);
                    routes::web::register(router);
                });
        })
        .with_middleware(move |middleware, _| {
            middleware.trust_hosts(ingress.hosts);
            // The identical IP/CIDR list was checked before constructing the builder.
            let _ = middleware.try_trust_proxies(ingress.proxies);
            middleware.append(RefuseLegacyStorage);
        })
        .with_errors(|errors, _| {
            http::api_v1::register_errors(errors);
            http::middleware::gateway::register_errors(errors);
        }))
}
