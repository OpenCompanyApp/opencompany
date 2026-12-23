//! Cache store. PHP's cache entries have another format, so Avok keeps its own tables.

use laravel::config::{
    self, Env,
    cache::{Cache, DatabaseStore},
};

#[config::section]
fn cache(env: &Env) -> Cache {
    let mut store = DatabaseStore::from_env(env);
    store.table = "web_cache".into();
    store.lock_table = "web_cache_locks".into();

    let mut cache = Cache::from_env(env);
    cache.add_store("database", store);
    cache
}
