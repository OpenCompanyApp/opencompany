//! Isolated databases for tests whose assertions require real commits.

use std::{
    future::Future,
    path::Path,
    process::{Command, Output},
};

use laravel::{
    config::database::ConnectionConfig,
    db::{AssertSqlSafe, Connection, DatabaseManager},
};
use url::Url;
use uuid::Uuid;

/// A connection outside the application's global resolver.
fn connect(url: &Url) -> Connection {
    DatabaseManager::new(&Default::default(), ".")
        .connect(ConnectionConfig::new(url.as_str()))
        .expect("scratch connection")
}

/// A database created from template0 and removed after the test, with no
/// application transaction around it. The URL stays private to this process.
#[derive(Clone)]
pub struct ScratchDatabase {
    /// A pool of its own, so its queries never join the application's transaction.
    #[allow(dead_code)]
    pub connection: Connection,
    url: Url,
}

impl ScratchDatabase {
    /// Run an operation against a uniquely named scratch database. Always close
    /// connections and clean it up, including when a test assertion panics.
    pub async fn run<F, T>(operation: impl FnOnce(Self) -> F)
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let env = app::testing::environment(Vec::new());
        let base = env
            .get::<String>("DATABASE_URL")
            .expect("tests require DATABASE_URL");
        let mut url =
            app::config::database::validate_url(&base, true).expect("unsafe test database URL");
        let admin = connect(&url);

        let random = Uuid::new_v4().simple().to_string();
        let name = format!("avok_scratch_{}_test", &random[..20]);
        // The identifier is wholly generated from a fixed prefix and hex UUID.
        let create = AssertSqlSafe(format!("CREATE DATABASE {name} TEMPLATE template0"));
        admin
            .query(create)
            .unprepared()
            .await
            .expect("create scratch database");

        url.set_path(&name);
        let scratch = Self {
            connection: connect(&url),
            url,
        };
        let result = tokio::spawn(operation(scratch)).await;

        let drop = AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"));
        admin
            .query(drop)
            .unprepared()
            .await
            .expect("drop scratch database");
        match result {
            Ok(_) => (),
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(error) => panic!("scratch database test did not finish: {error}"),
        }
    }

    /// Dedicated scratch URL for an application under test. Never log it.
    #[allow(dead_code)]
    pub fn url(&self) -> &str {
        self.url.as_str()
    }

    /// Migrate this database and build the application on it. Its requests commit
    /// on separate connections, so tests can race them.
    #[allow(dead_code)]
    pub fn application(&self) -> laravel::foundation::Application {
        use laravel::crypt::{Cipher, Encrypter};

        let migration = self.migrate();
        assert!(
            migration.status.success(),
            "{}",
            String::from_utf8_lossy(&migration.stderr)
        );
        let env = app::testing::environment(vec![
            ("APP_ENV".into(), "testing".into()),
            ("APP_URL".into(), "http://localhost".into()),
            ("DATABASE_URL".into(), self.url().into()),
            ("DB_WRITE_URL".into(), String::new()),
            ("DB_READ_HOSTS".into(), String::new()),
            ("SESSION_DRIVER".into(), "memory".into()),
            ("CACHE_STORE".into(), "memory".into()),
            ("QUEUE_CONNECTION".into(), "sync".into()),
            ("APP_KEY".into(), Encrypter::generate_key(Cipher::Aes256Cbc)),
        ]);
        app::app::configure(env)
            .expect("scratch application")
            .create()
    }

    /// Drive Laravel's actual CLI so tests cover migration registration, history
    /// and transaction semantics in addition to the baseline's SQL.
    pub fn migrate(&self) -> Output {
        Self::migrate_url(&self.url)
    }

    /// Run the same migration as another login role, such as an application role
    /// without superuser rights.
    #[allow(dead_code)]
    pub fn migrate_as(&self, role: &str, password: &str) -> Output {
        let mut url = self.url.clone();
        url.set_username(role).expect("scratch role name");
        url.set_password(Some(password))
            .expect("scratch role password");
        Self::migrate_url(&url)
    }

    fn migrate_url(url: &Url) -> Output {
        Command::new(env!("CARGO_BIN_EXE_avok"))
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
            .env("DATABASE_URL", url.as_str())
            .env("APP_ENV", "testing")
            .env("APP_URL", "http://localhost")
            .env("DB_WRITE_URL", "")
            .env("DB_READ_HOSTS", "")
            .args(["migrate", "--force"])
            .output()
            .expect("run avok migrate")
    }
}
