//! Isolated databases for tests whose assertions require real commits.

use std::{
    future::Future,
    path::Path,
    process::{Command, Output},
};

use laravel::db::sqlx::{self, PgPool};
use url::Url;
use uuid::Uuid;

/// A database created from template0 and removed after the test, with no
/// application transaction around it. The URL stays private to this process.
#[derive(Clone)]
pub struct ScratchDatabase {
    #[allow(dead_code)]
    pub pool: PgPool,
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
        let env = app::testing::environment();
        let base = env
            .get::<String>("DATABASE_URL")
            .expect("tests require DATABASE_URL");
        let mut url =
            app::config::database::validate_url(&base, true).expect("unsafe test database URL");
        let admin = PgPool::connect(url.as_str())
            .await
            .expect("connect to test base");

        let random = Uuid::new_v4().simple().to_string();
        let name = format!("avok_scratch_{}_test", &random[..20]);
        // The identifier is wholly generated from a fixed prefix and hex UUID.
        let create = sqlx::AssertSqlSafe(format!("CREATE DATABASE {name} TEMPLATE template0"));
        sqlx::raw_sql(create)
            .execute(&admin)
            .await
            .expect("create scratch database");

        url.set_path(&name);
        let setup = PgPool::connect(url.as_str()).await;
        let result = if let Ok(pool) = &setup {
            let scratch = Self {
                pool: pool.clone(),
                url,
            };
            let result = tokio::spawn(operation(scratch)).await;
            pool.close().await;
            Some(result)
        } else {
            None
        };

        let drop = sqlx::AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"));
        sqlx::raw_sql(drop)
            .execute(&admin)
            .await
            .expect("drop scratch database");
        match result.expect("connect to scratch database") {
            Ok(_) => (),
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(error) => panic!("scratch database test did not finish: {error}"),
        }
    }

    /// Return a Laravel connection without changing the app's global resolver.
    #[allow(dead_code)]
    pub fn connection(&self) -> laravel::db::AnyConnection {
        let options = self
            .url
            .as_str()
            .parse()
            .expect("scratch PostgreSQL options");
        let manager = laravel::db::DatabaseManager::new(&Default::default(), ".");
        manager
            .connect(laravel::config::database::ConnectionConfig::postgres(
                options,
            ))
            .expect("scratch connection")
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
        let mut env = app::testing::environment();
        env.set(vec![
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
