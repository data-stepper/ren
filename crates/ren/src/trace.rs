//! Diagnostic tracing: JSONL per ticket plus stderr in development.

use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

pub struct TraceGuard {
    pub _file: WorkerGuard,
}

pub fn init(ren_dir: &Path) -> anyhow::Result<TraceGuard> {
    std::fs::create_dir_all(ren_dir)?;
    let file_appender = tracing_appender::rolling::daily(ren_dir.join("logs"), "ren.jsonl");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let file_layer = tracing_subscriber::fmt::layer()
        .json()
        .with_writer(non_blocking)
        .with_current_span(true);
    let stderr_layer = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init();
    Ok(TraceGuard { _file: guard })
}
