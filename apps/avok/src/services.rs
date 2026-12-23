//! Settings and services that handlers, jobs and commands resolve from the container.

use std::{error::Error, sync::Arc};

use laravel::{config::Env, container::Registrar, crypt::Encrypter, session::MemoryStore};
use net::SafeClient;
use url::Url;

use crate::{
    config::{code::Code, files::FileSettings, vault::Vault, vfs},
    domains::{
        agents::catalog::AgentCatalog,
        events::{EventLog, Gateway, peer::Peer},
        integrations::{
            codex::Codex,
            mcp::Mcp,
            memory::Memory,
            providers::{AiSettings, provider_policy},
        },
        memory::Defaults as MemoryDefaults,
        routines::builtins::{BuiltinRegistry, BuiltinRoutine},
        runtime::{
            app_host::{AppHost, DisconnectedCodex, RuntimeDefaults},
            prompt::MemorySource,
            providers::{CodexCredentials, ProviderDefaults},
        },
        telegram::{digest, settings::TelegramSettings},
        workspace_admin::settings::SettingsDefaults,
    },
    http::handlers::{api_v1::client_config::ClientSettings, spa::Spa},
    models::user::Accounts,
};

/// Read every setting now, so a wrong value stops the start instead of a later request.
/// The returned function registers the services once Laravel builds its container.
pub(crate) fn from_env(
    env: &Env,
    database: &Url,
) -> Result<impl FnOnce(&mut Registrar) + use<>, Box<dyn Error>> {
    let vault = Arc::new(Vault::from_env(env));
    let codex = Arc::new(Codex::from_env(env)?);
    let mcp = Mcp::from_env(env, Arc::clone(&vault))?;
    let memory = Memory::from_env(env)?;
    let memory_defaults = MemoryDefaults::from_env(env);
    let provider_network = provider_policy(env)?;
    let runtime_defaults = Arc::new(RuntimeDefaults::from_env(env));
    let agent_catalog = AgentCatalog {
        catalog: opencompany_ai::Catalog::bundled()?,
        defaults: ProviderDefaults::from_env(env),
        codex: Arc::clone(&codex),
    };
    let event_log = EventLog::from_env(env);
    let gateway = Gateway::new(database.clone(), Peer::from_env(env)?);
    let code = Code::from_env(env);
    let files = FileSettings::from_env(env);
    let vfs = vfs::Settings::from_env(env);
    let telegram = TelegramSettings::from_env(env)?;
    let ai = AiSettings::from_env(env)?;
    let admin = SettingsDefaults::from_env(env)?;
    let client = ClientSettings::from_env(env);
    let spa = Spa::from_env(env)?;

    Ok(move |app: &mut Registrar| {
        app.instance(Accounts)
            .instance_as(vault)
            .instance_as(Arc::clone(&codex))
            .instance_as::<dyn CodexCredentials>(codex)
            .instance(mcp)
            .instance(memory)
            .instance(memory_defaults)
            .instance(agent_catalog)
            .instance(event_log)
            .instance(gateway)
            .instance(code)
            .instance(files)
            .instance(vfs)
            .instance(telegram)
            .instance(ai)
            .instance(admin)
            .instance(client)
            .instance(spa)
            .instance(BuiltinRegistry::new([(
                digest::ROUTINE,
                Arc::new(digest::TelegramDigest) as Arc<dyn BuiltinRoutine>,
            )]));

        app.singleton(move |_| {
            let policy = provider_network.clone();
            async move { Ok(SafeClient::new(policy)?) }
        });

        app.singleton(move |app| {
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
                host.mcp = Some(app.resolve::<Mcp>().await?);
                Ok(host)
            }
        });
        app.singleton(async |app| Ok(app.resolve::<AppHost>().await?.worker()));

        // One store per test application, so realtime revalidation reads the same sessions
        // as StartSession.
        app.singleton(async |_| Ok(MemoryStore::default()));
        app.sessions()
            .extend("memory", async |app| app.resolve::<MemoryStore>().await);
    })
}
