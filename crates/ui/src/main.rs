//! LumaRust UI — Slint flyout + settings. Превью на macOS поверх MockBackend;
//! на Windows будет реальный WindowsBackend + IPC + tray/hotkeys (Этап 6).

slint::include_modules!();

use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use monitor_core::models::{BackendKind, ConnectionType, MonitorId, MonitorInfo};
use monitor_core::MonitorBackend;

fn build_items(monitors: &[MonitorInfo]) -> Vec<MonitorItem> {
    monitors
        .iter()
        .map(|m| {
            let is_software = matches!(
                m.backend_kind,
                BackendKind::SoftwareOverlay | BackendKind::Gamma
            );
            // Внутренние WMI-дисплеи показываем в Sub-Zero (−20%), как в мокапе.
            let sub_zero = matches!(m.connection, ConnectionType::Wmi);
            let brightness = if sub_zero {
                -20.0
            } else {
                f32::from(m.current_brightness)
            };
            MonitorItem {
                name: m.name.clone().into(),
                brightness,
                brightness_text: format!("{}%", brightness as i32).into(),
                is_software,
                sub_zero,
                hidden: false,
                id: m.id.0.clone().into(),
            }
        })
        .collect()
}

/// System/Dark → тёмная палитра (0), Light → светлая (1). В превью System = dark.
fn theme_from_pref(pref: &str) -> i32 {
    if pref == "Light" {
        1
    } else {
        0
    }
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // Превью-бэкенд: MockBackend (4 монитора: WMI, 2x DDC/CI, overlay).
    let backend = std::sync::Arc::new(monitor_core::mock::MockBackend::new());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let monitors = rt.block_on(backend.list_monitors())?;

    let items: Rc<RefCell<Vec<MonitorItem>>> = Rc::new(RefCell::new(build_items(&monitors)));

    let flyout = Flyout::new()?;
    let settings = Settings::new()?;

    flyout.set_theme(0);
    flyout.set_linked(false);
    flyout.set_night_active(true); // Built-in Display в мокапе на −20%
    flyout.set_reset_enabled(true);

    settings.set_theme(0);
    settings.set_autostart(true);
    settings.set_link_default(false);
    settings.set_theme_pref("System".into());

    // Общий refresh: перерисовывает модель обоих окон из items.
    let flyout_weak = flyout.as_weak();
    let settings_weak = settings.as_weak();
    let items_for_refresh = items.clone();
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let model = ModelRc::new(VecModel::from(items_for_refresh.borrow().clone()));
        if let Some(f) = flyout_weak.upgrade() {
            f.set_monitor_model(model.clone());
        }
        if let Some(s) = settings_weak.upgrade() {
            s.set_monitor_model(model);
        }
    });
    refresh();

    // --- Открытие/закрытие Settings ---
    let settings_open = settings.as_weak();
    flyout.on_open_settings(move || {
        if let Some(s) = settings_open.upgrade() {
            let _ = s.show();
        }
    });
    let settings_close = settings.as_weak();
    settings.on_close_settings(move || {
        if let Some(s) = settings_close.upgrade() {
            let _ = s.hide();
        }
    });

    // --- Тема (System/Dark/Light) ---
    let flyout_weak = flyout.as_weak();
    let settings_weak = settings.as_weak();
    settings.on_theme_pref_changed(move || {
        let pref = settings_weak
            .upgrade()
            .map(|s| s.get_theme_pref().to_string())
            .unwrap_or_else(|| "System".to_string());
        let theme = theme_from_pref(&pref);
        if let Some(f) = flyout_weak.upgrade() {
            f.set_theme(theme);
        }
        if let Some(s) = settings_weak.upgrade() {
            s.set_theme(theme);
        }
    });

    // --- General toggles (превью: только логируем; на Windows — запись в config/Run) ---
    settings.on_autostart_changed(move || tracing::info!("autostart toggled"));
    settings.on_link_default_changed(move || tracing::info!("link displays by default toggled"));

    // --- Monitors tab: per-monitor toggles / software mode ---
    let items_hidden = items.clone();
    let refresh_hidden = refresh.clone();
    settings.on_monitor_hidden_toggled(move |id, hidden| {
        for it in items_hidden.borrow_mut().iter_mut() {
            if it.id.as_str() == id.as_str() {
                it.hidden = hidden;
            }
        }
        refresh_hidden();
        tracing::info!("monitor {id} hidden: {hidden}");
    });
    let items_subzero = items.clone();
    let refresh_subzero = refresh.clone();
    settings.on_monitor_subzero_toggled(move |id, sub| {
        for it in items_subzero.borrow_mut().iter_mut() {
            if it.id.as_str() == id.as_str() {
                it.sub_zero = sub;
            }
        }
        refresh_subzero();
        tracing::info!("monitor {id} sub-zero: {sub}");
    });
    settings.on_monitor_mode_changed(move |id, mode| {
        // На Windows — выбор Overlay/Gamma в config + set_gamma_devices.
        tracing::info!("software mode for {id}: {mode}");
    });

    // --- Header: link / rescan ---
    let flyout_link = flyout.as_weak();
    flyout.on_link_toggled(move || {
        let linked = flyout_link
            .upgrade()
            .map(|f| f.get_linked())
            .unwrap_or(false);
        tracing::info!("link displays: {linked}");
    });
    let flyout_rescan = flyout.as_weak();
    flyout.on_rescan_clicked(move || {
        if let Some(f) = flyout_rescan.upgrade() {
            f.set_status_text("Rescanning displays…".into());
        }
        tracing::info!("rescan displays");
    });

    // --- Footer: Night/Sub-Zero + Reset ---
    let items_night = items.clone();
    let refresh_night = refresh.clone();
    let flyout_night = flyout.as_weak();
    flyout.on_night_toggled(move || {
        // Slint уже переключил night-active до вызова колбэка.
        let night = flyout_night
            .upgrade()
            .map(|f| f.get_night_active())
            .unwrap_or(false);
        for it in items_night.borrow_mut().iter_mut() {
            if it.sub_zero {
                it.brightness = if night { -20.0 } else { 0.0 };
                it.brightness_text = format!("{}%", it.brightness as i32).into();
            }
        }
        refresh_night();
        tracing::info!("night/sub-zero toggled: {night}");
    });

    let backend_reset = backend.clone();
    let flyout_reset = flyout.as_weak();
    flyout.on_reset_clicked(move || {
        backend_reset.reset_software();
        if let Some(f) = flyout_reset.upgrade() {
            f.set_status_text("Software dimming reset".into());
        }
        tracing::info!("emergency reset via UI");
    });

    // --- Слайдер яркости: обновляем модель + бэкенд ---
    let items_bright = items.clone();
    let backend_bright = backend.clone();
    let refresh_bright = refresh;
    flyout.on_brightness_changed(move |id, value| {
        let mut found = false;
        for it in items_bright.borrow_mut().iter_mut() {
            if it.id.as_str() == id.as_str() {
                it.brightness = value;
                it.brightness_text = format!("{}%", value as i32).into();
                found = true;
                break;
            }
        }
        refresh_bright();
        if found {
            // Sub-Zero (<0) → оверлей на аппаратном 0%; превью-clamp в 0..100.
            let hw = value.clamp(0.0, 100.0) as u8;
            let _ = rt.block_on(backend_bright.set_brightness(&MonitorId(id.to_string()), hw));
        }
    });

    flyout.show()?;
    slint::run_event_loop()?;
    Ok(())
}
