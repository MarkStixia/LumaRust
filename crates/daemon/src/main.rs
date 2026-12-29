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

    // Первичное сканирование мониторов при старте: кэш не пуст, ошибка не глотается.
    match backend.list_monitors().await {
        Ok(monitors) => {
            tracing::info!(
                count = monitors.len(),
                "initial monitor scan at daemon startup"
            );
            for m in &monitors {
                tracing::info!(
                    name = %m.name,
                    ?m.backend_kind,
                    brightness = m.current_brightness,
                    id = %m.id.0,
                    "initial scan monitor"
                );
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "initial monitor scan FAILED at daemon startup");
        }
    }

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
    let (exit_tx, mut exit_rx) = tokio::sync::mpsc::channel::<()>(1);
    #[cfg(target_os = "windows")]
    {
        let handle = tokio::runtime::Handle::current();
        let notifier = Arc::new(ipc::ChangeNotifier::new());
        let notifier_rescan = notifier.clone();
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || notifier.fire());
        let (join, _hotkeys) = monitor_core::windows::hotkeys::spawn(
            backend.clone(),
            handle.clone(),
            &cfg.hotkeys.increase,
            &cfg.hotkeys.decrease,
            &cfg.hotkeys.reset,
            on_change.clone(),
        );
        let _ = join;
        // В standalone-daemon режиме flyout'а нет — клик по иконке только логируется.
        let on_toggle: Arc<dyn Fn() + Send + Sync> =
            Arc::new(|| tracing::info!("tray toggle requested (no UI in daemon mode)"));
        let on_settings: Arc<dyn Fn() + Send + Sync> =
            Arc::new(|| tracing::info!("tray menu: settings (no UI in daemon mode)"));
        // Rescan: трей уже сделал list_monitors; уведомляем IPC-клиентов об изменении.
        let on_rescan: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            tracing::info!("tray rescan: notifying IPC clients");
            notifier_rescan.fire();
        });
        // Tray Exit: сигнал главному циклу завершиться.
        let on_exit: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = exit_tx.try_send(());
        });
        // Standalone-daemon без UI: контекстное меню не показывается, только лог.
        let on_context_menu: Arc<dyn Fn(i32, i32) + Send + Sync> = Arc::new(|x, y| {
            tracing::info!(x, y, "tray context menu requested (no UI in daemon mode)");
        });
        monitor_core::windows::tray::spawn(
            backend.clone(),
            handle,
            on_toggle,
            on_settings,
            on_rescan,
            on_change,
            on_exit,
            on_context_menu,
        );
        tracing::info!("tray icon + global hotkeys started");
    }

    tracing::info!("lumarust daemon starting");
    let notifier = Arc::new(ipc::ChangeNotifier::new());
    tokio::select! {
        _ = ipc::run_server(backend.clone(), notifier) => {}
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("ctrl-c received, resetting software dimming");
            backend.reset_software();
        }
        #[cfg(target_os = "windows")]
        _ = exit_rx.recv() => {
            tracing::info!("tray exit requested, resetting software dimming");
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
        let backend = WindowsBackend::new();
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
