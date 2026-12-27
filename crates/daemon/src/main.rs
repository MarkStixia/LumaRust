//! Бинарь daemon'а: инициализация трейсинга, конфиг, выбор бэкенда, IPC-сервер,
//! аварийный сброс программного затемнения (hotkey / Ctrl+C / panic / --reset-software).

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

    let backend = select_backend(&cfg);

    // --reset-software: аварийный сброс программного затемнения при старте
    // (на случай, если предыдущий запуск оставил оверлеи затемнёнными).
    if std::env::args().any(|a| a == "--reset-software") {
        tracing::info!("--reset-software: сброс программного затемнения");
        backend.reset_software();
    }

    // Panic hook: восстановить gamma LUT и скрыть оверлеи при панике.
    let panic_backend = backend.clone();
    std::panic::set_hook(Box::new(move |_| {
        panic_backend.reset_software();
    }));

    // Tray + глобальные hotkey'ы (только Windows): отдельные Win32-потоки.
    #[cfg(target_os = "windows")]
    {
        let handle = tokio::runtime::Handle::current();
        monitor_core::windows::hotkeys::spawn(
            backend.clone(),
            handle.clone(),
            &cfg.hotkeys.increase,
            &cfg.hotkeys.decrease,
            &cfg.hotkeys.reset,
        );
        monitor_core::windows::tray::spawn(backend.clone(), handle);
        tracing::info!("tray icon + global hotkeys started");
    }

    tracing::info!("lumarust daemon starting");
    tokio::select! {
        _ = ipc::run_server(backend.clone()) => {}
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("ctrl-c received, resetting software dimming");
            backend.reset_software();
        }
    }
    Ok(())
}

/// Выбрать бэкенд: реальный WindowsBackend на Windows, MockBackend иначе.
fn select_backend(cfg: &config::Config) -> Arc<dyn MonitorBackend> {
    let _ = cfg;
    #[cfg(target_os = "windows")]
    {
        tracing::info!("using WindowsBackend (DDC/CI + WMI + SDR white level + software dimming)");
        let mut gamma_devices = std::collections::HashSet::new();
        for (id, mc) in &cfg.monitors {
            if mc.gamma_ramp {
                gamma_devices.insert(id.clone());
                if let Some((_, device)) = id.split_once('|') {
                    gamma_devices.insert(device.to_owned());
                }
            }
        }
        let mut backend = WindowsBackend::new();
        backend.set_gamma_devices(gamma_devices);
        backend.set_sub_zero(cfg.sub_zero);
        Arc::new(backend)
    }
    #[cfg(not(target_os = "windows"))]
    {
        tracing::info!("using MockBackend (non-Windows host)");
        Arc::new(MockBackend::new())
    }
}
