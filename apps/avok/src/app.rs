//! Compose the same migrations, ingress rules and routes for HTTP, CLI and tests.

use std::{error::Error, sync::Arc};

use laravel::config::{
    Env,
    cors::{Allowed, Cors},
};
use laravel::{
    crypt::Encrypter,
    foundation::{Application, ApplicationBuilder},
};
use net::SafeClient;

use crate::{
    config,
    domains::{
        events::{
            EventLog, Gateway,
            peer::{PEER_PATH, Peer},
        },
        memory::Defaults as MemoryDefaults,
        routines::builtins::{BuiltinRegistry, BuiltinRoutine},
        runtime::{
            app_host::{AppHost, DisconnectedCodex, RuntimeDefaults},
            prompt::MemorySource,
            providers::CodexCredentials,
        },
        telegram::digest,
    },
    http,
    models::accounts::Accounts,
    routes,
};

laravel::db::migrations!(fn migrations = "database/migrations");

/// Validate database and ingress settings before Laravel sees the environment.
/// The framework runs each migration plus its history insert in a single transaction.
pub fn configure(env: Env) -> Result<ApplicationBuilder, Box<dyn Error>> {
    let testing = env
        .get::<String>("APP_ENV")
        .is_some_and(|value| value.eq_ignore_ascii_case("testing"));
    let database = config::database::source(&env, testing)?;
    let ingress = http::middleware::Ingress::from_env(&env)?;
    let gateway_auth = http::middleware::gateway::Authenticate::from_env(&env);
    let api_throttle = http::middleware::ApiThrottle::from_env(&env);
    let event_log = EventLog::from_env(&env);
    let memory_defaults = MemoryDefaults::from_env(&env);
    let runtime_defaults = Arc::new(RuntimeDefaults::from_env(&env));
    let codex = Arc::new(crate::domains::integrations::codex::Codex::from_env(&env)?);
    let agent_catalog = crate::domains::agents::catalog::AgentCatalog {
        catalog: opencompany_ai::Catalog::bundled()?,
        defaults: crate::domains::runtime::providers::ProviderDefaults::from_env(&env),
        codex: Arc::clone(&codex),
    };
    let code = config::code::Code::from_env(&env);
    let stream_gateway = Gateway::new(database.clone(), Peer::from_env(&env)?);
    let vault = Arc::new(config::vault::Vault::from_env(&env));
    let file_settings = config::files::FileSettings::from_env(&env);
    let vfs_settings = config::vfs::Settings::from_env(&env);
    let provider_network = crate::domains::integrations::providers::provider_policy(&env)?;
    let ai_settings = crate::domains::integrations::providers::AiSettings::from_env(&env)?;
    let mcp = crate::domains::integrations::mcp::Mcp::from_env(&env, Arc::clone(&vault))?;
    let memory = crate::domains::integrations::memory::Memory::from_env(&env)?;
    let spa = http::handlers::spa::Spa::from_env(&env)?;
    let telegram = crate::domains::telegram::settings::TelegramSettings::from_env(&env)?;
    let telegram_digest: Arc<dyn BuiltinRoutine> = Arc::new(digest::TelegramDigest);
    let client_settings = http::handlers::api_v1::client_config::ClientSettings::from_env(&env);
    let admin_settings =
        crate::domains::workspace_admin::settings::SettingsDefaults::from_env(&env)?;

    let defaults = [
        ("APP_NAME", "OpenCompany"),
        ("SESSION_DRIVER", "database"),
        ("FEATURE_STORE", "memory"),
        ("SESSION_COOKIE", "avok_session"),
        ("CACHE_STORE", "database"),
        ("QUEUE_CONNECTION", "database"),
    ]
    .into_iter()
    .filter(|(key, _)| env.get::<String>(key).is_none())
    .collect::<Vec<_>>();

    Ok(Application::configure()
        .replace_env(env)
        .with_env("DATABASE_URL", database)
        .with_env("DB_CONNECTION", "pgsql")
        .with_envs(defaults)
        .with_config(move |config, env| {
            config::apply(config, env);
            config.cors = Cors {
                paths: vec!["api/v1".into(), "api/v1/*".into()],
                origins: Allowed::Only(ingress.cors_origins),
                ..Cors::default()
            };
        })
        .with_services(move |services| {
            services
                .instance(memory_defaults)
                .instance_as(vault)
                .instance(file_settings)
                .instance(vfs_settings)
                .instance(telegram)
                .instance(spa)
                .instance(client_settings)
                .instance(admin_settings)
                .instance(ai_settings)
                .instance_as(Arc::clone(&codex))
                .instance_as::<dyn CodexCredentials>(codex)
                .instance(mcp)
                .instance(memory)
                .instance(event_log)
                .instance(agent_catalog)
                .instance(code)
                .instance(BuiltinRegistry::new([(digest::ROUTINE, telegram_digest)]))
                .instance(stream_gateway)
                .instance(Accounts);
            services.singleton(move |_| {
                let policy = provider_network.clone();
                async move { Ok(SafeClient::new(policy)?) }
            });
            services.singleton(move |app| {
                let defaults = Arc::clone(&runtime_defaults);
                async move {
                    let encrypter = Encrypter::from_config(&app.config().app)?;
                    let events = app.resolve::<EventLog>().await?;
                    let network = app.resolve::<SafeClient>().await?;
                    let codex = app
                        .resolve::<dyn CodexCredentials>()
                        .await
                        .unwrap_or_else(|_| Arc::new(DisconnectedCodex));
                    let memory = app.resolve::<dyn MemorySource>().await.ok();
                    let mut host = defaults.host(encrypter, *events, network, codex, memory)?;
                    host.mcp = Some(
                        app.resolve::<crate::domains::integrations::mcp::Mcp>()
                            .await?,
                    );
                    Ok(host)
                }
            });
            services.singleton(|app| async move {
                let host = app.resolve::<AppHost>().await?;
                Ok(host.worker())
            });
            // Use one framework MemoryStore per test application so realtime
            // revalidation reads the same session store used by StartSession.
            services.singleton(|_| async { Ok(laravel::session::MemoryStore::default()) });
            services.sessions().extend("memory", |app| async move {
                app.resolve::<laravel::session::MemoryStore>().await
            });
        })
        .with_auth(|auth, _| {
            auth.session::<Accounts>();
        })
        .with_migrations(migrations())
        .with_routing(move |routing, _| {
            routing
                .health("/up")
                .api(move |router| routes::api_v1::register(router, api_throttle))
                .routes(move |router| {
                    routes::gateway::register(router, gateway_auth);
                    router
                        .middleware((
                            laravel::cookie::EncryptCookies::default(),
                            laravel::session::StartSession,
                        ))
                        .group(|router| {
                            router.get(
                                "/email/verify/{id}/{hash}",
                                http::handlers::api_v1::auth::verify_email,
                            );
                        });
                    router
                        .middleware((
                            laravel::cookie::EncryptCookies::default(),
                            laravel::session::StartSession,
                        ))
                        .group(|router| {
                            router.get(
                                "/telegram/link/{token}",
                                crate::domains::telegram::link::claim,
                            );
                        });
                    router
                        .prefix(crate::domains::agents::avatar::PREFIX)
                        .group(|router| {
                            router.get("/{avatar}", http::handlers::api_v1::agents::avatar);
                        });
                    router.get(
                        "/cal/{token}",
                        http::handlers::api_v1::files_calendar::calendar::public_feed,
                    );
                    router.get("/storage/{*path}", http::handlers::storage::avatar);
                    router.post(PEER_PATH, http::handlers::api_v1::realtime::peer);
                    router.fallback(http::handlers::spa::serve);
                });
        })
        .with_middleware(move |middleware, _| {
            middleware.trust_hosts(ingress.hosts);
            // The identical IP/CIDR list was checked before constructing the builder.
            let _ = middleware.try_trust_proxies(ingress.proxies);
        })
        .with_schedule(|schedule, _| {
            schedule
                .command("files:purge-expired")
                .daily()
                .without_overlapping();
            schedule
                .command("agent-runs:reconcile")
                .every_minute()
                .without_overlapping();
            schedule
                .command("telegram:reconcile")
                .every_minute()
                .without_overlapping();
            schedule
                .command("tables:purge-expired")
                .daily()
                .without_overlapping();
            schedule
                .command("routines:tick")
                .every_minute()
                .without_overlapping();
            schedule
                .command("routines:purge-expired")
                .daily()
                .without_overlapping();
            schedule
                .command("mcp:refresh-tools")
                .hourly()
                .without_overlapping();
        })
        .with_errors(|errors, _| {
            http::api_v1::register_errors(errors);
            http::middleware::gateway::register_errors(errors);
        }))
}
