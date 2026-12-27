//! Бинарь daemon'а: инициализация трейсинга, конфиг, выбор бэкенда, IPC-сервер.

use std::sync::Arc;

#[cfg(not(target_os = "windows"))]
use monitor_core::mock::MockBackend;
use monitor_core::MonitorBackend;
#[cfg(target_os = "windows")]
use monitor_core::WindowsBackend;

use lumarust_daemon::{config, ipc};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cfg = match config::load() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "config load failed, using defaults");
            config::Config::default()
        }
    };
    tracing::info!(?cfg, "loaded config");

    let backend: Arc<dyn MonitorBackend> = select_backend();
    tracing::info!("lumarust daemon starting");
    ipc::run_server(backend).await
}

/// Выбрать бэкенд: реальный WindowsBackend на Windows, MockBackend иначе.
fn select_backend() -> Arc<dyn MonitorBackend> {
    #[cfg(target_os = "windows")]
    {
        tracing::info!("using WindowsBackend (DDC/CI + WMI + SDR white level)");
        Arc::new(WindowsBackend::new())
    }
    #[cfg(not(target_os = "windows"))]
    {
        tracing::info!("using MockBackend (non-Windows host)");
        Arc::new(MockBackend::new())
    }
}
