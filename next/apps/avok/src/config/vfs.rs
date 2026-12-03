//! Installation-owned limits for VFS document and SQL workers.

use laravel::config::Env;
use opencompany_sandbox::{Limits, Worker};

/// The shell sets an additional per-invocation deadline and display budget.
#[derive(Clone)]
pub(crate) struct Settings {
    pub worker: Worker,
    pub process: Limits,
    pub sql: opencompany_sql::Limits,
    pub render: opencompany_render::Limits,
    pub sources: usize,
}

impl Settings {
    /// Configure decoders and renderers centrally. Tool arguments cannot raise limits.
    pub(crate) fn from_env(env: &Env) -> Self {
        let process = Limits::default();
        let sql = opencompany_sql::Limits::default();
        let render = opencompany_render::Limits::default();
        Self {
            worker: env
                .get::<String>("VFS_WORKER_BINARY")
                .map_or(Worker::CurrentExe, |path| Worker::Binary(path.into())),
            process: Limits {
                max_address_space_bytes: env
                    .get("VFS_WORKER_MEMORY_BYTES")
                    .unwrap_or(process.max_address_space_bytes),
                cpu_time_ms: env.get("VFS_WORKER_CPU_MS").unwrap_or(process.cpu_time_ms),
                wall_time_ms: env.get("VFS_WORKER_WALL_MS").unwrap_or(20_000),
                max_input_bytes: env
                    .get("VFS_WORKER_INPUT_BYTES")
                    .unwrap_or(process.max_input_bytes),
                max_output_bytes: env
                    .get("VFS_WORKER_OUTPUT_BYTES")
                    .unwrap_or(process.max_output_bytes),
                ..process
            },
            sql: opencompany_sql::Limits {
                max_input_bytes: env
                    .get("VFS_SQL_INPUT_BYTES")
                    .unwrap_or(sql.max_input_bytes),
                memory_bytes: env.get("VFS_SQL_MEMORY_BYTES").unwrap_or(sql.memory_bytes),
                timeout: std::time::Duration::from_millis(
                    env.get("VFS_SQL_TIMEOUT_MS")
                        .unwrap_or(sql.timeout.as_millis() as u64),
                ),
                max_rows: env.get("VFS_SQL_ROWS").unwrap_or(sql.max_rows),
            },
            render: opencompany_render::Limits {
                max_rows: env.get("VFS_RENDER_ROWS").unwrap_or(render.max_rows),
                max_pages: env.get("VFS_RENDER_PAGES").unwrap_or(render.max_pages),
                max_columns: env.get("VFS_RENDER_COLUMNS").unwrap_or(render.max_columns),
                max_source_bytes: env
                    .get("VFS_RENDER_SOURCE_BYTES")
                    .unwrap_or(render.max_source_bytes),
                max_output_bytes: env
                    .get("VFS_RENDER_OUTPUT_BYTES")
                    .unwrap_or(4 * 1024 * 1024),
                max_image_width: env
                    .get("VFS_RENDER_IMAGE_WIDTH")
                    .unwrap_or(render.max_image_width),
                max_image_height: env
                    .get("VFS_RENDER_IMAGE_HEIGHT")
                    .unwrap_or(render.max_image_height),
            },
            sources: env
                .get::<usize>("VFS_SQL_SOURCES")
                .unwrap_or(128)
                .clamp(1, 2000),
        }
    }
}
