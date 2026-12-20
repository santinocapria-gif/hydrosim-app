//! Inicialización de logs: consola + archivo diario rotativo.

use std::path::Path;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// Inicializa el logging global. Mantener vivo el `WorkerGuard` devuelto
/// hasta el final del programa para no perder líneas al cerrar.
///
/// Nivel configurable con la variable de entorno `HYDROSIM_LOG`
/// (sintaxis de `EnvFilter`, por defecto `info`).
pub fn init(log_dir: &Path, file_prefix: &str) -> std::io::Result<WorkerGuard> {
    std::fs::create_dir_all(log_dir)?;
    let appender = tracing_appender::rolling::daily(log_dir, file_prefix);
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_env("HYDROSIM_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    // try_init: no falla si ya había un subscriber (p. ej. en tests).
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_writer(std::io::stderr))
        .with(fmt::layer().with_ansi(false).with_writer(writer))
        .try_init();
    Ok(guard)
}
