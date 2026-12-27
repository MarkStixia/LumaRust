//! LumaRust UI — Slint flyout. Превью на macOS поверх MockBackend;
//! на Windows будет реальный WindowsBackend + IPC + tray/hotkeys (Этап 6).

slint::include_modules!();

use slint::{ComponentHandle, ModelRc, VecModel};

use monitor_core::models::BackendKind;
use monitor_core::MonitorBackend;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // Превью-бэкенд: MockBackend (4 монитора: WMI, 2x DDC/CI, overlay).
    let backend = monitor_core::mock::MockBackend::new();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let monitors = rt.block_on(backend.list_monitors())?;

    let items: Vec<MonitorItem> = monitors
        .iter()
        .map(|m| MonitorItem {
            name: m.name.clone().into(),
            brightness: f32::from(m.current_brightness),
            brightness_text: format!("{}%", m.current_brightness).into(),
            is_software: matches!(
                m.backend_kind,
                BackendKind::SoftwareOverlay | BackendKind::Gamma
            ),
            id: m.id.0.clone().into(),
        })
        .collect();

    let ui = Flyout::new()?;
    ui.set_monitor_model(ModelRc::new(VecModel::from(items)));

    ui.show()?;
    slint::run_event_loop()?;
    Ok(())
}
