//! LumaRust — единая точка входа.
//!
//! Без аргументов: трей + демон (IPC-сервер, воркер, hotkey'и) + скрытый Flyout;
//! клик по иконке трея переключает Flyout. С аргументами (подкоманды list/get/set/...
//! или флаги --list/--set/--offset/--vcp/--reset-software/--ping): консольный режим
//! через IPC, Slint UI не запускается.
//!
//! Бэкенд: на Windows — настоящий (DDC/CI + WMI + overlay/gamma), иначе MockBackend;
//! `--mock` принудительно MockBackend даже на Windows (превью без железа).

// GUI-subsystem: при запуске двойным кликом не открывать консольное окно
// (трей-приложение). На не-Windows таргетах атрибут игнорируется.
#![windows_subsystem = "windows"]

#[cfg(target_os = "windows")]
mod win_native;

slint::include_modules!();

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// One-shot gate: Settings subclass'ается один раз (окно переиспользуется;
/// ре-subclass записал бы orig = свой же wndproc → рекурсивный CallWindowProcW).
static SETTINGS_SUBCLASSED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

use anyhow::Context;
use clap::{Parser, Subcommand};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use lumarust_daemon::config::{self, Config, MonitorConfig};
use lumarust_daemon::ipc::{self, ChangeNotifier};
use lumarust_daemon::protocol::{Request, Response};
use monitor_core::models::{BackendKind, ConnectionType, MonitorId, MonitorInfo};
use monitor_core::subzero::sub_zero_mapping;
use monitor_core::worker::{BrightnessWorker, WorkerConfig};
use monitor_core::MonitorBackend;

#[derive(Parser)]
#[command(
    name = "lumarust",
    version,
    about = "LumaRust — monitor brightness control"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,

    /// List monitors with current brightness.
    #[arg(long)]
    list: bool,
    /// Read monitor brightness: --get <id>.
    #[arg(long, value_name = "ID")]
    get: Option<String>,
    /// Set brightness: --set <id> --value <0..100>.
    #[arg(long, value_name = "ID")]
    set: Option<String>,
    /// Value for --set/--panel (0..=100).
    #[arg(long, value_name = "0..100")]
    value: Option<u8>,
    /// Set built-in panel (WMI) brightness: --panel <0..100>.
    #[arg(long, value_name = "0..100")]
    panel: Option<u8>,
    /// Relative adjustment: --offset <id> --delta <-10|+10>.
    #[arg(long, value_name = "ID")]
    offset: Option<String>,
    /// Delta for --offset (signed).
    #[arg(long, allow_hyphen_values = true, value_name = "DELTA")]
    delta: Option<i16>,
    /// VCP operation: --vcp <id> --code <code> [--value <0..255>].
    #[arg(long, value_name = "ID")]
    vcp: Option<String>,
    /// VCP code (decimal or hex) for --vcp.
    #[arg(long, value_name = "CODE")]
    code: Option<String>,
    /// Emergency reset of software dimming.
    #[arg(long)]
    reset_software: bool,
    /// Check daemon liveness.
    #[arg(long)]
    ping: bool,
    /// Write a full monitor-detection diagnostic report to
    /// %LOCALAPPDATA%\LumaRust\diagnose.txt (DisplayConfig, DDC/CI, WMI, backend list).
    #[arg(long)]
    diagnose: bool,
    /// MockBackend: preview without real hardware.
    #[arg(long, global = true)]
    mock: bool,
    /// QA: показать окно в уже запущенном GUI — flyout | settings:0|1|2 | tray-menu.
    #[arg(long, value_name = "TARGET", hide = true)]
    ui_show: Option<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// List monitors with current brightness.
    List,
    /// Read monitor brightness.
    Get { id: String },
    /// Set brightness (0..=100).
    Set { id: String, value: u8 },
    /// Relative brightness adjustment (e.g. `-10` or `+10`).
    Offset {
        id: String,
        #[arg(allow_hyphen_values = true)]
        delta: i16,
    },
    /// Read arbitrary VCP code (decimal or hex).
    VcpGet { id: String, code: String },
    /// Set arbitrary VCP code.
    VcpSet { id: String, code: String, value: u8 },
    /// Set built-in panel brightness (WMI).
    Panel { value: u8 },
    /// Emergency reset of software dimming.
    ResetSoftware,
    /// Check daemon liveness.
    Ping,
}

/// Разобрать VCP-код: `0x10`/`0X10` (hex) либо decimal (`16`).
fn parse_vcp(s: &str) -> anyhow::Result<u8> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Ok(u8::from_str_radix(hex, 16)?)
    } else {
        Ok(s.parse::<u8>()?)
    }
}

fn request_from_cli(cli: &Cli) -> anyhow::Result<Option<Request>> {
    if let Some(cmd) = &cli.cmd {
        return Ok(Some(match cmd {
            Cmd::List => Request::List,
            Cmd::Get { id } => Request::Get { id: id.clone() },
            Cmd::Set { id, value } => Request::Set {
                id: id.clone(),
                value: *value,
            },
            Cmd::Offset { id, delta } => Request::Offset {
                id: id.clone(),
                delta: *delta,
            },
            Cmd::VcpGet { id, code } => Request::VcpGet {
                id: id.clone(),
                code: parse_vcp(code)?,
            },
            Cmd::VcpSet { id, code, value } => Request::VcpSet {
                id: id.clone(),
                code: parse_vcp(code)?,
                value: *value,
            },
            Cmd::Panel { value } => Request::Panel { value: *value },
            Cmd::ResetSoftware => Request::ResetSoftware,
            Cmd::Ping => Request::Ping,
        }));
    }

    let mut req = None;
    if cli.list {
        req = Some(Request::List);
    }
    if let Some(id) = &cli.get {
        req = Some(Request::Get { id: id.clone() });
    }
    if let Some(value) = cli.panel {
        req = Some(Request::Panel { value });
    }
    if let Some(id) = &cli.set {
        let value = cli
            .value
            .ok_or_else(|| anyhow::anyhow!("--set requires --value <0..100>"))?;
        req = Some(Request::Set {
            id: id.clone(),
            value,
        });
    }
    if let Some(id) = &cli.offset {
        let delta = cli
            .delta
            .ok_or_else(|| anyhow::anyhow!("--offset requires --delta <-10|+10>"))?;
        req = Some(Request::Offset {
            id: id.clone(),
            delta,
        });
    }
    if let Some(id) = &cli.vcp {
        let code = cli
            .code
            .clone()
            .ok_or_else(|| anyhow::anyhow!("--vcp requires --code <code>"))?;
        let code = parse_vcp(&code)?;
        req = Some(match cli.value {
            Some(value) => Request::VcpSet {
                id: id.clone(),
                code,
                value,
            },
            None => Request::VcpGet {
                id: id.clone(),
                code,
            },
        });
    }
    if cli.reset_software {
        req = Some(Request::ResetSoftware);
    }
    if cli.ping {
        req = Some(Request::Ping);
    }
    Ok(req)
}

/// Консольный режим: один запрос к работающему демону и печать ответа.
/// Если демон не запущен (пайп/сокет недоступен) — на Windows прямой опрос
/// WindowsBackend без демона, иначе понятная ошибка с именем недоступного пайпа.
fn run_cli(req: Request) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    attach_parent_console();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    match rt.block_on(ipc::request(&req)) {
        Ok(resp) => print_cli_response(req, resp),
        Err(e) => {
            #[cfg(target_os = "windows")]
            {
                tracing::warn!(
                    error = %e,
                    "daemon unreachable; querying backend directly (no daemon running)"
                );
                run_cli_direct(req)
            }
            #[cfg(not(target_os = "windows"))]
            Err(e.context("IPC unavailable (is lumarust-daemon running?)"))
        }
    }
}

/// Печать ответа демона в консоль.
fn print_cli_response(req: Request, resp: Response) -> anyhow::Result<()> {
    match (req, resp) {
        (Request::Ping, Response::Pong) => println!("pong"),
        (Request::List, Response::Monitors { monitors }) => {
            if monitors.is_empty() {
                println!("no monitors");
                return Ok(());
            }
            println!("{:<44} {:<16} {:>5}", "ID", "BACKEND", "BRIGHT");
            for m in &monitors {
                println!(
                    "{:<44} {:<16} {:>4}%",
                    m.id.0,
                    format!("{:?}", m.backend_kind).to_lowercase(),
                    m.current_brightness
                );
            }
        }
        (Request::Get { .. }, Response::Brightness { value }) => println!("{value}"),
        (Request::VcpGet { .. }, Response::Vcp { code, value }) => {
            println!("VCP {code:#04x} = {value}")
        }
        (
            Request::Set { .. }
            | Request::Offset { .. }
            | Request::VcpSet { .. }
            | Request::Panel { .. }
            | Request::ResetSoftware,
            Response::Ok,
        ) => println!("ok"),
        (_, Response::Err { message }) => anyhow::bail!("{message}"),
        _ => anyhow::bail!("unexpected response from daemon"),
    }
    Ok(())
}

/// Прямой опрос WindowsBackend без демона (CLI-фолбэк, когда пайп недоступен).
#[cfg(target_os = "windows")]
fn run_cli_direct(req: Request) -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let backend = Arc::new(monitor_core::WindowsBackend::new());
    rt.block_on(async {
        match req {
            Request::Ping => println!("pong (direct, no daemon)"),
            Request::List => {
                let monitors = backend.list_monitors().await?;
                if monitors.is_empty() {
                    println!("no monitors");
                    return Ok::<(), anyhow::Error>(());
                }
                println!("{:<44} {:<16} {:>5}", "ID", "BACKEND", "BRIGHT");
                for m in &monitors {
                    println!(
                        "{:<44} {:<16} {:>4}%",
                        m.id.0,
                        format!("{:?}", m.backend_kind).to_lowercase(),
                        m.current_brightness
                    );
                }
            }
            Request::Get { id } => {
                let value = backend.get_brightness(&MonitorId::new(id)).await?;
                println!("{value}");
            }
            Request::Set { id, value } => {
                backend.set_brightness(&MonitorId::new(id), value).await?;
                println!("ok");
            }
            Request::Offset { id, delta } => {
                let mid = MonitorId::new(id);
                let cur = backend.get_brightness(&mid).await?;
                let next = (i16::from(cur) + delta).clamp(0, 100) as u8;
                backend.set_brightness(&mid, next).await?;
                println!("ok");
            }
            Request::VcpGet { id, code } => {
                let value = backend.get_vcp(&MonitorId::new(id), code).await?;
                println!("VCP {code:#04x} = {value}");
            }
            Request::VcpSet { id, code, value } => {
                backend.set_vcp(&MonitorId::new(id), code, value).await?;
                println!("ok");
            }
            Request::Panel { value } => {
                // Встроенная панель — первый WMI-монитор (как в daemon IPC).
                let monitors = backend.list_monitors().await?;
                match monitors
                    .iter()
                    .find(|m| m.connection == ConnectionType::Wmi)
                {
                    Some(m) => {
                        backend.set_brightness(&m.id, value).await?;
                        println!("ok");
                    }
                    None => println!("no internal (WMI) panel found"),
                }
            }
            Request::ResetSoftware => {
                backend.reset_software();
                println!("ok");
            }
        }
        Ok::<(), anyhow::Error>(())
    })
}

/// Присоединить консоль родителя (PowerShell/cmd), чтобы println!/eprintln! GUI-режима
/// (windows_subsystem) печатались в терминал, а не в никуда.
#[cfg(target_os = "windows")]
fn attach_parent_console() {
    use windows::Win32::Foundation::GENERIC_WRITE;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, GetFileType, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_WRITE, FILE_TYPE_CHAR,
        FILE_TYPE_DISK, FILE_TYPE_PIPE, FILE_TYPE_REMOTE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    // SAFETY: AttachConsole/CreateFileW/SetStdHandle/GetFileType — стандартные console-вызовы.
    unsafe {
        // Если stdio уже валиден (перенаправление в файл/пайп, например
        // `lumarust.exe --list > out.txt` или запуск через ssh) — не трогаем его:
        // AttachConsole+CONOUT$ затёр бы перенаправление, и вывод ушёл бы
        // в screen buffer консоли, став невидимым для получателя.
        let out_handle = GetStdHandle(STD_OUTPUT_HANDLE).unwrap_or_default();
        let file_type = GetFileType(out_handle);
        if file_type == FILE_TYPE_DISK
            || file_type == FILE_TYPE_PIPE
            || file_type == FILE_TYPE_CHAR
            || file_type == FILE_TYPE_REMOTE
        {
            return;
        }
        // BOOL; false если у родителя нет консоли (запуск двойным кликом) — не ошибка.
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        // Переоткрыть stdout/stderr против присоединённой консоли: GUI-subsystem
        // стартует с detached stdio, иначе вывод не попадёт в терминал.
        let out = CreateFileW(
            windows::core::w!("CONOUT$"),
            GENERIC_WRITE.0,
            FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        );
        if let Ok(out) = out {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, out);
            let _ = SetStdHandle(STD_ERROR_HANDLE, out);
        }
    }
}

/// `Rc<VecModel>` с asserted Send/Sync: мутация модели происходит только на
/// UI-потоке (Slint-колбэки и `invoke_from_event_loop`), кросс-поток — лишь
/// через notify-канал, поэтому гонок за внутренним RefCell нет.
#[derive(Clone)]
struct UiModel(Rc<VecModel<MonitorItem>>);
// SAFETY: VecModel трогается только на UI-потоке.
unsafe impl Send for UiModel {}
// SAFETY: см. Send — состояние читается/пишется под UI-потоком.
unsafe impl Sync for UiModel {}

fn rebuild_items(items: &mut Vec<MonitorItem>, monitors: &[MonitorInfo], cfg: &Config) {
    items.clear();
    for m in monitors {
        let mc = cfg.monitors.get(&m.id.0);
        let name = mc
            .and_then(|c| c.name.as_ref())
            .cloned()
            .unwrap_or_else(|| m.name.clone());
        let hidden = mc.map(|c| c.hidden).unwrap_or(false);
        // Пер-мониторный override; по умолчанию Sub-Zero включён для внутренних WMI-панелей (как в мокапе).
        let sub_zero = mc
            .and_then(|c| c.sub_zero)
            .unwrap_or(matches!(m.connection, ConnectionType::Wmi));
        let brightness = if cfg.restore_on_startup {
            mc.and_then(|c| c.brightness)
                .map(f32::from)
                .unwrap_or(f32::from(m.current_brightness))
        } else {
            f32::from(m.current_brightness)
        };
        let is_software = matches!(
            m.backend_kind,
            BackendKind::SoftwareOverlay | BackendKind::Gamma
        );
        // Gamma LUT vs Overlay — для ComboBox "Затемнение" на вкладке Monitors.
        let gamma_ramp = mc.map(|c| c.gamma_ramp).unwrap_or(false);
        // Бейдж типа подключения для вкладки Monitors (DDC / WMI / SDR / SW).
        let type_badge = match m.connection {
            ConnectionType::DdcCi => "DDC",
            ConnectionType::Wmi => "WMI",
            ConnectionType::SdrWhiteLevel => "SDR",
            ConnectionType::Overlay => "SW",
        };
        items.push(MonitorItem {
            name: name.into(),
            brightness,
            brightness_text: format!("{}%", brightness as i32).into(),
            is_software,
            type_badge: type_badge.into(),
            sub_zero,
            gamma_ramp,
            hidden,
            id: m.id.0.clone().into(),
        });
    }
}

/// Обёртка для разделения Slint-окон (Flyout/Settings не Sync из-за Cell внутри)
/// между потоками. Реальный доступ к окнам — только из event loop; Arc/Mutex
/// здесь лишь разделяют хендл, поэтому unsafe Send+Sync sound.
struct SendSync<T>(T);
unsafe impl<T> Send for SendSync<T> {}
unsafe impl<T> Sync for SendSync<T> {}
impl<T> std::ops::Deref for SendSync<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// System → реальная системная тема Windows (AppsUseLightTheme: 0=dark, 1=light),
/// Dark → тёмная (0), Light → светлая (1).
fn theme_from_pref(pref: &str) -> i32 {
    match pref {
        "Light" => 1,
        "Dark" => 0,
        _ => system_theme_mode(),
    }
}

#[cfg(target_os = "windows")]
fn system_theme_mode() -> i32 {
    win_native::read_system_theme()
}

#[cfg(not(target_os = "windows"))]
fn system_theme_mode() -> i32 {
    0
}

/// Выставляет системный акцент Windows + режим (dark/light) в глобал `Theme`.
/// Глобал общий для Flyout и Settings (один инстанс на compilation unit), поэтому
/// достаточно одного set через любой экземпляр окна. Вызывается на старте и при
/// смене theme-pref — ползунки/свитчи/индикаторы перекрашиваются без polling.
/// Выставить системный акцент + режим в конкретный инстанс глобала `Theme`.
/// Глобал-синглтон в Slint — на каждый window-root свой instанс, поэтому вызываем
/// для каждого окна (Flyout / Settings / TrayMenu) отдельно при создании.
#[cfg(target_os = "windows")]
fn set_theme_global(theme: Theme, mode: i32) {
    let dark = mode == 0;
    let (r, g, b) = win_native::read_system_accent(dark);
    let (orr, og, ob) = win_native::on_accent_for(r, g, b);
    let argb = |c: (u8, u8, u8)| -> slint::Color {
        slint::Color::from_argb_encoded(
            0xFF00_0000 | ((c.0 as u32) << 16) | ((c.1 as u32) << 8) | (c.2 as u32),
        )
    };
    theme.set_mode(mode);
    theme.set_accent(argb((r, g, b)));
    theme.set_on_accent(argb((orr, og, ob)));
}

#[cfg(target_os = "windows")]
fn apply_system_theme(flyout: &Flyout) {
    let mode = win_native::read_system_theme(); // 0 = dark, 1 = light
    set_theme_global(flyout.global::<Theme>(), mode);
}

#[cfg(not(target_os = "windows"))]
fn apply_system_theme(_flyout: &Flyout) {}

/// System → реальный язык UI Windows (LANG_RUSSIAN primary id = 0x19);
/// иначе по env LANG/LC_ALL (macOS/Linux).
#[cfg(target_os = "windows")]
fn system_language_is_russian() -> bool {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    let lang = unsafe { GetUserDefaultUILanguage() };
    tracing::info!(
        lang = format!("0x{:X}", lang),
        primary = lang & 0x3FF,
        "GetUserDefaultUILanguage"
    );
    (lang & 0x3FF) == 0x19
}

#[cfg(not(target_os = "windows"))]
fn system_language_is_russian() -> bool {
    std::env::var("LANG")
        .or_else(|_| std::env::var("LC_ALL"))
        .map(|v| v.to_lowercase().contains("ru"))
        .unwrap_or(false)
}

/// Язык интерфейса: "Russian" -> true, "English" -> false, "System" -> системный.
fn language_is_russian(pref: &str) -> bool {
    match pref {
        "Russian" => true,
        "English" => false,
        _ => system_language_is_russian(),
    }
}

/// Выставляет язык (ru) в глобал `L10n` (общий для всех окон compilation unit).
fn apply_language(flyout: &Flyout, pref: &str) {
    let ru = language_is_russian(pref);
    tracing::info!(pref, ru, "apply_language: L10n.ru set");
    flyout.global::<L10n>().set_ru(ru);
}

/// Локализованные статус-строки футера (toast) по языку.
fn status_rescanning(lang: &str) -> String {
    if language_is_russian(lang) {
        "Пересканирование дисплеев…".to_owned()
    } else {
        "Rescanning displays…".to_owned()
    }
}
fn status_found(lang: &str, count: usize) -> String {
    if language_is_russian(lang) {
        format!("Найдено дисплеев: {}", count)
    } else {
        format!("Found {} displays", count)
    }
}
fn status_rescan_failed(lang: &str, e: &str) -> String {
    if language_is_russian(lang) {
        format!("Сбой пересканирования: {e}")
    } else {
        format!("Rescan failed: {e}")
    }
}
fn status_reset_done(lang: &str) -> String {
    if language_is_russian(lang) {
        "Программное затемнение сброшено".to_owned()
    } else {
        "Software dimming reset".to_owned()
    }
}
fn status_night_no_subzero(lang: &str) -> String {
    if language_is_russian(lang) {
        "Включите Sub-Zero в настройках монитора".to_owned()
    } else {
        "Enable Sub-Zero in Settings → Monitors".to_owned()
    }
}

/// Логическая высота Flyout по числу видимых мониторов. Окно подстраивается
/// под контент: header(36) + outer_padding(16) + list_padding(12) +
/// sum(if sub_zero {76} else {56}) + (visible_count-1)*8 spacing + footer(44)
/// + status_bar(32 если виден), clamp 160..440. Высоты строк совпадают с
/// MonitorRow.height. Держим в Rust, т.к. Slint-выражения не агрегируют модель.
fn flyout_logical_height(items: &[MonitorItem], status_visible: bool) -> f32 {
    let visible: Vec<&MonitorItem> = items.iter().filter(|i| !i.hidden).collect();
    // Сумма высот строк: Sub-Zero 76px, обычный 56px — совпадает с MonitorRow.height.
    let rows_h: f32 = visible
        .iter()
        .map(|i| if i.sub_zero { 76.0 } else { 56.0 })
        .sum();
    let count = visible.len();
    // Ячейки раскладки Window (VerticalLayout padding 8 + spacing 4) и разделитель
    // футера учтены явно, чтобы окно было точно по контенту: без пустой зоны снизу
    // и без обрезки подписей нижнего слайдера.
    let mut h = 36.0 // header
        + 16.0 // window padding (8px + 8px)
        + 12.0 // window VerticalLayout spacing (3 gap * 4px)
        + 1.0 // footer divider (1px line)
        + 12.0 // list padding (6px + 6px ScrollView)
        + rows_h
        + (count.saturating_sub(1) as f32) * 8.0 // spacing между строками
        + 44.0; // footer
    if status_visible {
        h += 32.0; // status toast
    }
    h.clamp(160.0, 440.0)
}

fn save_cfg(cfg: &Arc<Mutex<Config>>) {
    let guard = cfg.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(e) = config::save(&guard) {
        tracing::warn!(error = %e, "config save failed");
    }
}

fn cfg_lock(cfg: &Arc<Mutex<Config>>) -> std::sync::MutexGuard<'_, Config> {
    cfg.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(target_os = "windows")]
type ConcreteBackend = monitor_core::WindowsBackend;
#[cfg(not(target_os = "windows"))]
type ConcreteBackend = monitor_core::mock::MockBackend;

fn select_backend(
    cfg: &Arc<Mutex<Config>>,
    mock: bool,
) -> (Arc<dyn MonitorBackend>, Option<Arc<ConcreteBackend>>) {
    #[cfg(target_os = "windows")]
    {
        if mock {
            tracing::info!("--mock: using MockBackend");
            return (Arc::new(monitor_core::mock::MockBackend::new()), None);
        }
        tracing::info!("using WindowsBackend (DDC/CI + WMI + SDR white level + software dimming)");
        let cfg_guard = cfg_lock(cfg);
        let mut gamma_devices = std::collections::HashSet::new();
        for (id, mc) in &cfg_guard.monitors {
            if mc.gamma_ramp {
                gamma_devices.insert(id.clone());
                if let Some((_, device)) = id.split_once('|') {
                    gamma_devices.insert(device.to_owned());
                }
            }
        }
        let backend_arc: Arc<monitor_core::WindowsBackend> =
            Arc::new(monitor_core::WindowsBackend::new());
        backend_arc.set_gamma_devices(gamma_devices);
        backend_arc.set_sub_zero(cfg_guard.sub_zero);
        drop(cfg_guard);
        (backend_arc.clone(), Some(backend_arc))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (cfg, mock);
        tracing::info!("using MockBackend (non-Windows host)");
        (Arc::new(monitor_core::mock::MockBackend::new()), None)
    }
}
fn run_gui(cli: &Cli) -> anyhow::Result<()> {
    let cfg = match config::load() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "config load failed, using defaults");
            Config::default()
        }
    };
    let cfg = Arc::new(Mutex::new(cfg));
    tracing::info!("config loaded");

    let (backend, concrete_backend) = select_backend(&cfg, cli.mock);
    #[cfg(not(target_os = "windows"))]
    let _ = &concrete_backend;
    let worker = Arc::new(BrightnessWorker::new(
        backend.clone(),
        WorkerConfig::default(),
    ));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        // GUI-процесс: один worker + минимум blocking-потоков — экономия RAM (стеки
        // потоков). Блокирующие вызовы (DDC/CI, WMI) всё равно уходят в spawn_blocking.
        .worker_threads(1)
        .max_blocking_threads(2)
        .build()?;
    let handle = rt.handle().clone();

    // IPC-сервер: CLI-клиенты и внешние инструменты говорят с этим процессом.
    let notifier = Arc::new(ChangeNotifier::new());
    {
        let backend = backend.clone();
        let notifier = notifier.clone();
        rt.spawn(async move {
            if let Err(e) = ipc::run_server(backend, notifier).await {
                tracing::warn!(error = %e, "ipc server stopped");
            }
        });
    }

    let flyout = Flyout::new()?;
    tracing::info!("slint flyout window created");
    // Ранний toolwindow-патч: окно создаётся как normal app-window (кнопка в таскбаре).
    // Ставим TOOLWINDOW сразу, до первого show — чтобы кнопки в таскбаре не было.
    #[cfg(target_os = "windows")]
    if let Some(hwnd) = win_native::find_hwnd_by_title("LumaRust") {
        win_native::set_toolwindow_style_early(hwnd);
    }
    // Системный акцент + режим Windows в глобал Theme — один раз на старте.
    apply_system_theme(&flyout);
    // Язык интерфейса (L10n.ru) из config.language — один раз на старте.
    apply_language(&flyout, &cfg_lock(&cfg).language);

    let items: Arc<Mutex<Vec<MonitorItem>>> = Arc::new(Mutex::new(Vec::new()));

    // Две модели: all_model (все мониторы, включая скрытые) → Settings (вкладка
    // Monitors с переключателями Hide/Sub-Zero); visible_model (только !hidden) →
    // Flyout (for-тело = MonitorRow без обёртки if). Раньше была одна модель +
    // `if item.hidden` внутри for-цикла, что ломало расчёт высоты строк (0px) и
    // складывало мониторы бутербродом. set_row_data при drag, set_vec — при rescan.
    let all_model = Arc::new(UiModel(Rc::new(VecModel::from(Vec::new()))));
    let visible_model = Arc::new(UiModel(Rc::new(VecModel::from(Vec::new()))));

    let items_for_refresh = items.clone();
    let all_for_refresh = all_model.clone();
    let visible_for_refresh = visible_model.clone();
    let flyout_height_weak = flyout.as_weak();
    let refresh: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let items_clone = items_for_refresh
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        all_for_refresh.0.set_vec(items_clone.clone());
        let visible: Vec<MonitorItem> = items_clone.iter().filter(|i| !i.hidden).cloned().collect();
        visible_for_refresh.0.set_vec(visible.clone());
        // Динамическая высота Flyout: окно подстраивается под число видимых
        // мониторов, без пустоты на фикс. 380px. refresh() дёргается при старте,
        // rescan и переключении Hide/Sub-Zero — высота всегда актуальна.
        if let Some(f) = flyout_height_weak.upgrade() {
            let status_visible = !f.get_status_text().as_str().is_empty();
            let h = flyout_logical_height(&visible, status_visible);
            f.set_flyout_height(h);
            // Если Flyout видим — пересчитать позицию у панели задач под новую
            // высоту (иначе окно «висит» выше таскбара после сжатия).
            #[cfg(target_os = "windows")]
            {
                let win = f.window();
                if win.is_visible() {
                    if let Some(hwnd) = win_native::find_hwnd_by_title("LumaRust") {
                        let scale = win.scale_factor();
                        let phys_w = (360.0 * scale) as i32;
                        let phys_h = (h * scale).round() as i32;
                        let (x, y) = win_native::flyout_position_near_taskbar(hwnd, phys_w, phys_h);
                        win_native::show_flyout_window(hwnd, x, y, phys_w, phys_h);
                    }
                }
            }
        }
    });

    // Flyout привязан к отфильтрованной visible_model; Settings привяжет
    // all_model в фабрике (лениво).
    flyout.set_monitor_model(ModelRc::from(visible_model.0.clone()));

    // Изменения из CLI/hotkey/трея → обновление UI внутри event loop Slint.
    let refresh_for_notify = refresh.clone();
    notifier.set(Arc::new(move || {
        let f = refresh_for_notify.clone();
        let _ = slint::invoke_from_event_loop(move || f());
    }));

    // Первичная загрузка мониторов.
    let monitors = rt.block_on(worker.list_monitors())?;
    tracing::info!(count = monitors.len(), "initial monitor scan at UI startup");
    for m in &monitors {
        tracing::info!(
            name = %m.name,
            backend = ?m.backend_kind,
            brightness = m.current_brightness,
            "initial scan monitor"
        );
    }
    rebuild_items(
        &mut items.lock().unwrap_or_else(|p| p.into_inner()),
        &monitors,
        &cfg_lock(&cfg),
    );

    {
        let c = cfg_lock(&cfg);
        let theme = theme_from_pref(&c.theme);
        flyout.set_theme(theme);
        flyout.set_linked(c.link_default);
        flyout.set_night_active(c.sub_zero);
        // Лунка в футере + Reset: активны, если хоть один монитор уже в Sub-Zero (< 0%),
        // т.е. есть программное затемнение, которое можно сбросить.
        let any_night = items
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|it| it.brightness < 0.0 || (it.is_software && it.brightness < 100.0));
        flyout.set_any_night(any_night);
        flyout.set_reset_enabled(any_night);
    }
    refresh();

    // --- Ленивое окно Settings ---
    // Создаётся при первом открытии (шестерёнка / пункт меню трея), уничтожается при
    // закрытии — не держит Slint-буфер и HWND в трее (экономия resident set).
    #[cfg(target_os = "windows")]
    let hotkeys_ctrl: Arc<Mutex<Option<monitor_core::windows::hotkeys::HotkeyController>>> =
        Arc::new(Mutex::new(None));
    #[cfg(target_os = "windows")]
    let hotkeys_ctrl_cb = hotkeys_ctrl.clone();

    let settings_slot: Arc<SendSync<Mutex<Option<Settings>>>> =
        Arc::new(SendSync(Mutex::new(None)));
    // Flyout в слоте: Weak<Flyout> не Sync, а фабрика должна быть Send+Sync (её
    // дёргает трей-поток). SendSync обходит требование Sync для Slint-окон.
    let flyout_weak_cell: Arc<SendSync<Mutex<Option<slint::Weak<Flyout>>>>> =
        Arc::new(SendSync(Mutex::new(Some(flyout.as_weak()))));

    // Фабрика Settings: создаёт окно, привязывает модель + конфигурацию + все колбэки.
    // Вызывается лениво из event loop (on_open_settings / пункт меню трея).
    let make_settings: Arc<dyn Fn() -> Settings + Send + Sync> = {
        let items = items.clone();
        let cfg = cfg.clone();
        let all_model = all_model.clone();
        let refresh = refresh.clone();
        let flyout_weak_cell = flyout_weak_cell.clone();
        let settings_slot = settings_slot.clone();
        #[cfg(target_os = "windows")]
        let concrete_backend = concrete_backend.clone();
        #[cfg(target_os = "windows")]
        let hotkeys_ctrl_cb = hotkeys_ctrl_cb.clone();
        Arc::new(move || {
            let s = Settings::new().expect("Settings::new failed");
            s.set_monitor_model(ModelRc::from(all_model.0.clone()));
            {
                let c = cfg_lock(&cfg);
                let theme = theme_from_pref(&c.theme);
                s.set_theme(theme);
                s.set_autostart(c.autostart);
                s.set_restore_on_startup(c.restore_on_startup);
                s.set_link_default(c.link_default);
                s.set_theme_pref(c.theme.clone().into());
                s.set_language_pref(c.language.clone().into());
                s.set_hotkey_increase(c.hotkeys.increase.clone().into());
                s.set_hotkey_decrease(c.hotkeys.decrease.clone().into());
                s.set_hotkey_reset(c.hotkeys.reset.clone().into());
                // Глобалы L10n/Theme — свой instанс на каждый window-root: выставляем
                // язык + системный акцент именно для этого окна Settings.
                s.global::<L10n>().set_ru(language_is_russian(&c.language));
                #[cfg(target_os = "windows")]
                set_theme_global(s.global::<Theme>(), theme);
            }
            // Win11 backdrop для Settings (применяется сразу после создания HWND).
            #[cfg(target_os = "windows")]
            if let Some(hwnd) = win_native::find_settings_hwnd() {
                let dark = theme_from_pref(&cfg_lock(&cfg).theme) == 0;
                let mica = win_native::apply_settings_dwm(hwnd, dark);
                s.set_mica(mica);
                win_native::set_window_sun_icon(hwnd);
            }
            // --- Тема (System/Dark/Light): палитра + config + DWM dark mode ---
            s.on_theme_pref_changed({
                let cfg = cfg.clone();
                let flyout_weak_cell = flyout_weak_cell.clone();
                let settings_slot = settings_slot.clone();
                move || {
                    let pref = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                        .map(|s| s.get_theme_pref().to_string())
                        .unwrap_or_else(|| "System".to_string());
                    cfg.lock().unwrap_or_else(|p| p.into_inner()).theme = pref.clone();
                    save_cfg(&cfg);
                    let theme = theme_from_pref(&pref);
                    if let Some(f) = flyout_weak_cell
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone()
                        .and_then(|w| w.upgrade())
                    {
                        f.set_theme(theme);
                        // Перечитать вариант акцента под новый dark/light (System↔Light).
                        apply_system_theme(&f);
                    }
                    if let Some(s) = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                    {
                        s.set_theme(theme);
                        // Собственный глобал Theme этого окна Settings — перечитать акцент.
                        #[cfg(target_os = "windows")]
                        set_theme_global(s.global::<Theme>(), theme);
                    }
                    #[cfg(target_os = "windows")]
                    {
                        let dark = theme == 0;
                        if let Some(hwnd) = win_native::find_hwnd_by_title("LumaRust") {
                            win_native::set_dark_mode(hwnd, dark);
                        }
                        if let Some(hwnd) = win_native::find_settings_hwnd() {
                            win_native::set_dark_mode(hwnd, dark);
                        }
                    }
                }
            });

            // --- Язык (System/Russian/English): L10n.ru + config ---
            s.on_language_changed({
                let cfg = cfg.clone();
                let flyout_weak_cell = flyout_weak_cell.clone();
                let settings_slot = settings_slot.clone();
                move || {
                    let pref = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                        .map(|s| s.get_language_pref().to_string())
                        .unwrap_or_else(|| "System".to_string());
                    cfg.lock().unwrap_or_else(|p| p.into_inner()).language = pref.clone();
                    save_cfg(&cfg);
                    if let Some(f) = flyout_weak_cell
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone()
                        .and_then(|w| w.upgrade())
                    {
                        apply_language(&f, &pref);
                    }
                    // Собственный глобал L10n этого окна Settings — переключить язык
                    // сразу, без перезакрытия окна.
                    if let Some(s) = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                    {
                        s.global::<L10n>().set_ru(language_is_russian(&pref));
                    }
                }
            });

            // --- Autostart: config + HKCU\...\Run ---
            s.on_autostart_changed({
                let cfg = cfg.clone();
                let settings_slot = settings_slot.clone();
                move || {
                    let autostart = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                        .map(|s| s.get_autostart())
                        .unwrap_or(false);
                    cfg.lock().unwrap_or_else(|p| p.into_inner()).autostart = autostart;
                    save_cfg(&cfg);
                    #[cfg(target_os = "windows")]
                    if let Err(e) = win_native::set_autostart(autostart) {
                        tracing::warn!(error = %e, "autostart registry write failed");
                    }
                    tracing::info!("autostart: {autostart}");
                }
            });

            // --- Восстанавливать яркость при старте: config ---
            s.on_restore_on_startup_changed({
                let cfg = cfg.clone();
                let settings_slot = settings_slot.clone();
                move || {
                    let restore = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                        .map(|s| s.get_restore_on_startup())
                        .unwrap_or(true);
                    cfg.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .restore_on_startup = restore;
                    save_cfg(&cfg);
                    tracing::info!("restore_on_startup: {restore}");
                }
            });

            // --- Link displays by default ---
            s.on_link_default_changed({
                let cfg = cfg.clone();
                let settings_slot = settings_slot.clone();
                move || {
                    let link = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                        .map(|s| s.get_link_default())
                        .unwrap_or(false);
                    cfg.lock().unwrap_or_else(|p| p.into_inner()).link_default = link;
                    save_cfg(&cfg);
                    tracing::info!("link displays by default: {link}");
                }
            });

            // --- Вкладка Monitors: hide / sub-zero / software mode / имя ---
            s.on_monitor_hidden_toggled({
                let items = items.clone();
                let refresh = refresh.clone();
                let cfg = cfg.clone();
                move |id, hidden| {
                    cfg.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .monitors
                        .entry(id.to_string())
                        .or_default()
                        .hidden = hidden;
                    save_cfg(&cfg);
                    for it in items.lock().unwrap_or_else(|p| p.into_inner()).iter_mut() {
                        if it.id.as_str() == id.as_str() {
                            it.hidden = hidden;
                        }
                    }
                    refresh();
                    tracing::info!("monitor {id} hidden: {hidden}");
                }
            });

            s.on_monitor_subzero_toggled({
                let items = items.clone();
                let refresh = refresh.clone();
                let cfg = cfg.clone();
                move |id, sub| {
                    cfg.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .monitors
                        .entry(id.to_string())
                        .or_default()
                        .sub_zero = Some(sub);
                    save_cfg(&cfg);
                    for it in items.lock().unwrap_or_else(|p| p.into_inner()).iter_mut() {
                        if it.id.as_str() == id.as_str() {
                            it.sub_zero = sub;
                        }
                    }
                    refresh();
                    tracing::info!("monitor {id} sub-zero: {sub}");
                }
            });

            s.on_monitor_mode_changed({
                let cfg = cfg.clone();
                let items = items.clone();
                let refresh = refresh.clone();
                #[cfg(target_os = "windows")]
                let concrete_backend = concrete_backend.clone();
                move |id, mode| {
                    let gamma = mode == "Gamma LUT";
                    cfg.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .monitors
                        .entry(id.to_string())
                        .or_default()
                        .gamma_ramp = gamma;
                    save_cfg(&cfg);
                    // Обновляем модель, иначе ComboBox current-index отскокнет назад
                    // (биндинг current-index: item.gamma-ramp ? 1 : 0).
                    for it in items.lock().unwrap_or_else(|p| p.into_inner()).iter_mut() {
                        if it.id.as_str() == id.as_str() {
                            it.gamma_ramp = gamma;
                        }
                    }
                    refresh();
                    #[cfg(target_os = "windows")]
                    if let Some(wb) = concrete_backend.as_ref() {
                        wb.set_gamma_device(&id, gamma);
                    }
                    tracing::info!("software mode for {id}: {mode}");
                }
            });

            s.on_monitor_name_changed({
                let items = items.clone();
                let refresh = refresh.clone();
                let cfg = cfg.clone();
                move |id, name| {
                    cfg.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .monitors
                        .entry(id.to_string())
                        .or_default()
                        .name = Some(name.to_string());
                    save_cfg(&cfg);
                    for it in items.lock().unwrap_or_else(|p| p.into_inner()).iter_mut() {
                        if it.id.as_str() == id.as_str() {
                            it.name = name.clone().into();
                        }
                    }
                    refresh();
                    tracing::info!("monitor {id} renamed: {name}");
                }
            });

            // --- Hotkey'и: живая перерегистрация через HotkeyController ---
            s.on_hotkey_captured({
                let cfg = cfg.clone();
                let settings_slot = settings_slot.clone();
                #[cfg(target_os = "windows")]
                let hotkeys_ctrl_cb = hotkeys_ctrl_cb.clone();
                move |slot, raw, mods| {
                    let raw_str = raw.to_string();
                    let mods_str = mods.to_string();
                    // Escape (или пустой символ) — отмена перехвата.
                    if raw_str == "\u{1b}" || raw_str.is_empty() {
                        return;
                    }
                    // Стрелки приходят как X11-коды F700..F703.
                    let key_name: String = match raw_str.as_str() {
                        "\u{F700}" => "Up".to_string(),
                        "\u{F701}" => "Down".to_string(),
                        "\u{F702}" => "Left".to_string(),
                        "\u{F703}" => "Right".to_string(),
                        other => other.to_uppercase(),
                    };
                    let combo_str = format!("{mods_str}{key_name}");
                    {
                        let mut c = cfg.lock().unwrap_or_else(|p| p.into_inner());
                        match slot.as_str() {
                            "increase" => c.hotkeys.increase = combo_str.clone(),
                            "decrease" => c.hotkeys.decrease = combo_str.clone(),
                            "reset" => c.hotkeys.reset = combo_str.clone(),
                            _ => {}
                        }
                    }
                    save_cfg(&cfg);
                    if let Some(s) = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                    {
                        match slot.as_str() {
                            "increase" => s.set_hotkey_increase(combo_str.clone().into()),
                            "decrease" => s.set_hotkey_decrease(combo_str.clone().into()),
                            "reset" => s.set_hotkey_reset(combo_str.clone().into()),
                            _ => {}
                        }
                    }
                    #[cfg(target_os = "windows")]
                    {
                        let (inc, dec, rst) = {
                            let c = cfg.lock().unwrap_or_else(|p| p.into_inner());
                            (
                                c.hotkeys.increase.clone(),
                                c.hotkeys.decrease.clone(),
                                c.hotkeys.reset.clone(),
                            )
                        };
                        if let Some(ctrl) = hotkeys_ctrl_cb
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .as_ref()
                        {
                            ctrl.reconfigure(&inc, &dec, &rst);
                        }
                    }
                    tracing::info!("hotkey {slot} -> {combo_str}");
                }
            });

            // --- Закрытие Settings: скрыть + уничтожить окно (освободить память) ---
            s.on_close_settings({
                let settings_slot = settings_slot.clone();
                move || {
                    if let Some(s) = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                    {
                        let _ = s.hide();
                    }
                    // Отложенное уничтожение: не дропать окно внутри его же колбэка.
                    let _ = slint::invoke_from_event_loop({
                        let settings_slot = settings_slot.clone();
                        move || {
                            let mut g = settings_slot.lock().unwrap_or_else(|p| p.into_inner());
                            *g = None;
                            drop(g);
                            #[cfg(target_os = "windows")]
                            win_native::trim_working_set();
                        }
                    });
                }
            });

            // Закрытие окна (крестик / Alt+F4): скрыть + отложенное уничтожение.
            s.window().on_close_requested({
                let settings_slot = settings_slot.clone();
                move || {
                    if let Some(s) = settings_slot
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
                    {
                        let _ = s.window().hide();
                    }
                    let _ = slint::invoke_from_event_loop({
                        let settings_slot = settings_slot.clone();
                        move || {
                            let mut g = settings_slot.lock().unwrap_or_else(|p| p.into_inner());
                            *g = None;
                            drop(g);
                            #[cfg(target_os = "windows")]
                            win_native::trim_working_set();
                        }
                    });
                    slint::CloseRequestResponse::HideWindow
                }
            });

            s
        })
    };

    // --- Открытие Settings: ленивое создание + показать ---
    let settings_slot_open = settings_slot.clone();
    let make_settings_open = make_settings.clone();
    #[cfg(target_os = "windows")]
    let flyout_weak_settings = flyout.as_weak();
    flyout.on_open_settings(move || {
        let mut slot = settings_slot_open.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_none() {
            *slot = Some(make_settings_open());
        }
        if let Some(s) = slot.as_ref() {
            tracing::info!("settings opened (lazy)");
            // Блок 4: скрыть flyout при открытии Settings.
            #[cfg(target_os = "windows")]
            {
                let fw = flyout_weak_settings.clone();
                if let Some(f) = fw.upgrade() {
                    let _ = f.window().hide();
                }
            }
            let _ = s.show();
            // Win11: dark mode + backdrop применяются после show(), когда HWND реален
            // (ленивое создание: до show() HWND ещё не существует).
            #[cfg(target_os = "windows")]
            if let Some(hwnd) = win_native::find_settings_hwnd() {
                let dark = s.get_theme() == 0;
                let mica = win_native::apply_settings_dwm(hwnd, dark);
                s.set_mica(mica);
                // Popup: toolwindow (нет кнопки в таскбаре) + центрирование + sun-иконка.
                win_native::apply_settings_popup_full(hwnd);
                // One-shot subclass: непрерывно держим toolwindow + sun-иконку на
                // WM_WINDOWPOSCHANGED (перебиваем асинхронный winit reset).
                if !SETTINGS_SUBCLASSED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    win_native::subclass_settings_popup(hwnd);
                }
            }
            // Отложенный re-find HWND: сразу после show() заголовок Slint ещё не
            // установлен → find_settings_hwnd может вернуть None. Пере-ищем с
            // задержками и пере-применим popup-настройку.
            #[cfg(target_os = "windows")]
            std::thread::spawn(|| {
                for ms in [150u64, 600, 1500] {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    if let Some(hwnd) = win_native::find_settings_hwnd() {
                        win_native::apply_settings_popup_full(hwnd);
                        if !SETTINGS_SUBCLASSED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            win_native::subclass_settings_popup(hwnd);
                        }
                    }
                }
            });
        }
    });

    // --- Шапка: link / rescan ---
    let flyout_link = flyout.as_weak();
    flyout.on_link_toggled(move || {
        let linked = flyout_link
            .upgrade()
            .map(|f| f.get_linked())
            .unwrap_or(false);
        tracing::info!("link displays: {linked}");
    });

    let flyout_rescan = flyout.as_weak();
    let items_rescan = items.clone();
    let refresh_rescan = refresh.clone();
    let worker_rescan = worker.clone();
    let handle_rescan = handle.clone();
    let cfg_rescan = cfg.clone();
    flyout.on_rescan_clicked(move || {
        let cfg_snap = cfg_rescan.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(f) = flyout_rescan.upgrade() {
            f.set_status_text(status_rescanning(&cfg_snap.language).into());
        }
        let worker = worker_rescan.clone();
        let items = items_rescan.clone();
        let refresh = refresh_rescan.clone();
        let fw = flyout_rescan.clone();
        handle_rescan.spawn(async move {
            let result = worker.list_monitors().await;
            let _ = slint::invoke_from_event_loop(move || match result {
                Ok(monitors) => {
                    rebuild_items(
                        &mut items.lock().unwrap_or_else(|p| p.into_inner()),
                        &monitors,
                        &cfg_snap,
                    );
                    refresh();
                    if let Some(f) = fw.upgrade() {
                        f.set_status_text(status_found(&cfg_snap.language, monitors.len()).into());
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "rescan failed");
                    if let Some(f) = fw.upgrade() {
                        f.set_status_text(
                            status_rescan_failed(&cfg_snap.language, &e.to_string()).into(),
                        );
                    }
                }
            });
        });
    });

    // --- Футер: Night/Sub-Zero + Reset ---
    let items_night = items.clone();
    let refresh_night = refresh.clone();
    let flyout_night = flyout.as_weak();
    let cfg_night = cfg.clone();
    let worker_night = worker.clone();
    let handle_night = handle.clone();
    #[cfg(target_os = "windows")]
    let windows_backend_night = concrete_backend.clone();
    flyout.on_night_toggled(move || {
        // Slint уже переключил night-active до вызова колбэка.
        let night = flyout_night
            .upgrade()
            .map(|f| f.get_night_active())
            .unwrap_or(false);
        // Edge case: включение Sub-Zero, но ни у одного монитора он не включён ->
        // подсказка, состояние не меняем (откатываем night-active, который Slint
        // уже переключил до вызова колбэка).
        let has_subzero = items_night
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|it| it.sub_zero);
        if night && !has_subzero {
            let lang = cfg_night
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .language
                .clone();
            if let Some(f) = flyout_night.upgrade() {
                f.set_night_active(false); // откат переключения
                f.set_status_text(status_night_no_subzero(&lang).into());
            }
            // Авто-очистка подсказки через 3 секунды.
            let fw_clear = flyout_night.clone();
            let handle_clear = handle_night.clone();
            handle_clear.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(f) = fw_clear.upgrade() {
                        f.set_status_text("".into());
                    }
                });
            });
            return;
        }
        cfg_night.lock().unwrap_or_else(|p| p.into_inner()).sub_zero = night;
        save_cfg(&cfg_night);
        #[cfg(target_os = "windows")]
        if let Some(wb) = windows_backend_night.as_ref() {
            wb.set_sub_zero(night);
        }
        // Обновляем модель и собираем затронутые мониторы для реальной отправки
        // яркости (иначе переключение луны — только визуальное, железо не меняется).
        let affected: Vec<(String, f32, bool, bool)> = {
            let mut guard = items_night.lock().unwrap_or_else(|p| p.into_inner());
            let mut v = Vec::new();
            for it in guard.iter_mut() {
                if it.sub_zero {
                    it.brightness = if night { -20.0 } else { 0.0 };
                    it.brightness_text = format!("{}%", it.brightness as i32).into();
                    v.push((
                        it.id.to_string(),
                        it.brightness,
                        it.sub_zero,
                        it.is_software,
                    ));
                }
            }
            v
        };
        // Отложенный refresh: set_vec + set_flyout_height + show_flyout_window
        // выполняются на следующем тике event loop, вне scope wndproc/dispatch
        // night-toggled (иначе RefCell re-entrancy: SUBCLASS.borrow_mut() под
        // борроу flyout_wndproc, который держится через CallWindowProcW).
        let rn = refresh_night.clone();
        let _ = slint::invoke_from_event_loop(move || rn());
        let worker = worker_night.clone();
        let handle = handle_night.clone();
        handle.spawn(async move {
            for (mid, brightness, sub_zero, is_software) in affected {
                let mon_id = MonitorId::new(mid.clone());
                let state = sub_zero_mapping(brightness, sub_zero, is_software);
                let ov_id = if is_software {
                    mon_id.clone()
                } else {
                    match mid.split_once('|') {
                        Some((_, device)) => MonitorId::new(format!("overlay|{device}")),
                        None => mon_id.clone(),
                    }
                };
                let result: anyhow::Result<()> = async {
                    if !is_software {
                        worker.set_brightness(&mon_id, state.hardware).await?;
                    }
                    worker
                        .set_brightness(&ov_id, state.overlay_brightness)
                        .await?;
                    Ok(())
                }
                .await;
                if let Err(e) = result {
                    tracing::warn!(
                        error = %e,
                        monitor = %mid,
                        "night toggle brightness set failed"
                    );
                }
            }
        });
        // Синхронизируем лунку и Reset после переключения night/sub-zero.
        let any_night = items_night
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|it| it.brightness < 0.0 || (it.is_software && it.brightness < 100.0));
        if let Some(f) = flyout_night.upgrade() {
            f.set_any_night(any_night);
            f.set_reset_enabled(any_night);
        }
        tracing::info!("night/sub-zero toggled: {night}");
    });

    let backend_reset = backend.clone();
    let notifier_reset = notifier.clone();
    let flyout_reset = flyout.as_weak();
    let items_reset = items.clone();
    let refresh_reset = refresh.clone();
    let cfg_reset = cfg.clone();
    flyout.on_reset_clicked(move || {
        backend_reset.reset_software();
        notifier_reset.fire();
        // Сбросить программное затемнение в модели: Sub-Zero (<0%) -> 0%,
        // [SW] мониторы -> 100% (оверлей очищен reset_software -> полная яркость).
        {
            let mut guard = items_reset.lock().unwrap_or_else(|p| p.into_inner());
            for it in guard.iter_mut() {
                if it.brightness < 0.0 {
                    it.brightness = 0.0;
                }
                if it.is_software {
                    it.brightness = 100.0;
                }
                it.brightness_text = format!("{}%", it.brightness as i32).into();
            }
        }
        refresh_reset();
        if let Some(f) = flyout_reset.upgrade() {
            let lang = cfg_reset
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .language
                .clone();
            f.set_status_text(status_reset_done(&lang).into());
            f.set_any_night(false);
            f.set_reset_enabled(false);
            f.set_night_active(false);
        }
        tracing::info!("emergency reset via UI");
    });

    // --- Ползунок/колесо яркости: оптимистичное обновление модели + очередь воркера ---
    let items_bright = items.clone();
    let all_bright = all_model.clone();
    let visible_bright = visible_model.clone();
    let flyout_link_bright = flyout.as_weak();

    // Дебаунс-персист яркости (restore_on_startup): при drag яркость пишется в
    // pending-карту; отдельный поток ждёт 600 мс тишины и один раз коммитит её
    // в config.toml. (slint::Timer не Clone, поэтому debounce-поток через mpsc.)
    let pending_bright: Arc<Mutex<HashMap<String, u8>>> = Arc::new(Mutex::new(HashMap::new()));
    let (bright_tx, bright_rx) = std::sync::mpsc::channel::<()>();
    {
        let pb = pending_bright.clone();
        let cfg_s = cfg.clone();
        std::thread::spawn(move || {
            loop {
                // Ждём первый сигнал изменения яркости.
                if bright_rx.recv().is_err() {
                    break;
                }
                // Дебаунс: пока приходят сигналы, сбрасываем таймер; 600 мс тишины → коммит.
                loop {
                    match bright_rx.recv_timeout(std::time::Duration::from_millis(600)) {
                        Ok(()) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                let pending: HashMap<String, u8> =
                    std::mem::take(&mut *pb.lock().unwrap_or_else(|p| p.into_inner()));
                if pending.is_empty() {
                    continue;
                }
                let count = pending.len();
                {
                    let mut c = cfg_s.lock().unwrap_or_else(|p| p.into_inner());
                    for (id, val) in pending {
                        c.monitors
                            .entry(id)
                            .or_insert_with(MonitorConfig::default)
                            .brightness = Some(val);
                    }
                }
                save_cfg(&cfg_s);
                tracing::debug!(count, "brightness persisted to config");
            }
        });
    }
    let worker_bright = worker.clone();
    let handle_bright = handle.clone();
    let pb_bright = pending_bright.clone();
    let bright_tx_bright = bright_tx.clone();
    flyout.on_brightness_changed(move |id, value| {
        // Оптимистично обновляем items и строку модели in-place (set_row_data),
        // НЕ пересоздавая ModelRc — иначе drag обрывается на первом же шаге.
        let (idx, sub_zero, is_software, any_night) = {
            let mut guard = items_bright.lock().unwrap_or_else(|p| p.into_inner());
            let idx = guard.iter().position(|it| it.id.as_str() == id.as_str());
            // any_night считаем ПОСЛЕ обновления яркости: «есть программное
            // затемнение» = любой монитор < 0% ИЛИ [SW] < 100%.
            let any_night = guard
                .iter()
                .any(|it| it.brightness < 0.0 || (it.is_software && it.brightness < 100.0));
            match idx {
                Some(i) => {
                    guard[i].brightness = value;
                    guard[i].brightness_text = format!("{}%", value as i32).into();
                    (Some(i), guard[i].sub_zero, guard[i].is_software, any_night)
                }
                None => (None, false, false, any_night),
            }
        };
        if let Some(i) = idx {
            let (item, vis_idx) = {
                let guard = items_bright.lock().unwrap_or_else(|p| p.into_inner());
                let item = guard[i].clone();
                // visible-индекс = число нескрытых мониторов до i (позиция в
                // отфильтрованной visible_model, которую рендерит Flyout).
                let vis_idx = guard.iter().take(i).filter(|x| !x.hidden).count();
                (item, vis_idx)
            };
            all_bright.0.set_row_data(i, item.clone());
            visible_bright.0.set_row_data(vis_idx, item);
        }
        // Лунка в футере подсвечивается, когда хотя бы один монитор ушёл в Sub-Zero.
        // Reset активен при том же условии (есть что сбрасывать).
        if let Some(f) = flyout_link_bright.upgrade() {
            f.set_any_night(any_night);
            f.set_reset_enabled(any_night);
        }

        let linked = flyout_link_bright
            .upgrade()
            .map(|f| f.get_linked())
            .unwrap_or(false);
        // linked: применяем яркость ко всем видимым мониторам, каждый со своими
        // флагами (sub_zero, is_software) — иначе DDC-монитор получил бы SW-кривую
        // и наоборот. Обновляем все видимые строки в items + all_model + visible_model.
        let targets: Vec<(String, bool, bool)> = if linked {
            let mut guard = items_bright.lock().unwrap_or_else(|p| p.into_inner());
            let mut v = Vec::new();
            let mut vis_idx = 0usize;
            for (i, it) in guard.iter_mut().enumerate() {
                if it.hidden {
                    continue;
                }
                it.brightness = value;
                it.brightness_text = format!("{}%", value as i32).into();
                let item = it.clone();
                all_bright.0.set_row_data(i, item.clone());
                visible_bright.0.set_row_data(vis_idx, item);
                vis_idx += 1;
                v.push((it.id.to_string(), it.sub_zero, it.is_software));
            }
            v
        } else {
            vec![(id.to_string(), sub_zero, is_software)]
        };

        // Дебаунс-персист: кладём яркость в pending-карту и.signal debounce-потоку.
        {
            let mut pb = pb_bright.lock().unwrap_or_else(|p| p.into_inner());
            for (mid, _, _) in &targets {
                pb.insert(mid.clone(), value as u8);
            }
        }
        let _ = bright_tx_bright.send(());

        let worker = worker_bright.clone();
        let handle = handle_bright.clone();
        handle.spawn(async move {
            for (mid, sub_zero, is_software) in targets {
                let mon_id = MonitorId::new(mid.clone());
                // Единая монотонная кривая Sub-Zero (monitor_core::sub_zero):
                // hardware фиксируется, оверлей берёт остаток — без скачков.
                let state = sub_zero_mapping(value, sub_zero, is_software);
                let ov_id = if is_software {
                    mon_id.clone()
                } else {
                    match mid.split_once('|') {
                        Some((_, device)) => MonitorId::new(format!("overlay|{device}")),
                        None => mon_id.clone(),
                    }
                };
                let result: anyhow::Result<()> = async {
                    // Аппаратный монитор: фиксируем аппаратную яркость (DDC/CI/WMI/SDR),
                    // оверлей добавляет Sub-Zero-затемнение поверх. Программный [SW]
                    // монитор: mon_id == ov_id (один и тот же оверлей), hardware всегда 0
                    // — отдельный вызов set_brightness(mon_id, 0) мгновенно ставит
                    // alpha 217 (сплошной чёрный) и мигает перед реальным значением на
                    // каждом шаге drag. Поэтому для [SW] делаем только overlay-вызов.
                    if !is_software {
                        worker.set_brightness(&mon_id, state.hardware).await?;
                    }
                    worker
                        .set_brightness(&ov_id, state.overlay_brightness)
                        .await?;
                    Ok(())
                }
                .await;
                if let Err(e) = result {
                    tracing::warn!(error = %e, monitor = %mid, "brightness set failed");
                }
            }
        });
    });

    // × в шапке flyout: скрыть окно и освободить working set (как при focus loss).
    let flyout_hide_btn = flyout.as_weak();
    flyout.on_hide_clicked(move || {
        if let Some(f) = flyout_hide_btn.upgrade() {
            tracing::info!("flyout_hide: hidden via header × button");
            let _ = f.window().hide();
        }
        #[cfg(target_os = "windows")]
        win_native::trim_working_set();
    });

    // Декор flyout (DWM corner+dark+border, toolwindow, focus-loss subclass) —
    // ОДИН раз после первого показа, когда HWND реален и DWM-атрибуты применяются.
    #[cfg(target_os = "windows")]
    let flyout_dwm_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(target_os = "windows")]
    let on_hide_focus: Arc<dyn Fn() + Send + Sync> = Arc::new({
        let flyout_weak = flyout.as_weak();
        move || {
            let fw = flyout_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(f) = fw.upgrade() {
                    tracing::info!("flyout_hide: hidden via focus loss");
                    let _ = f.window().hide();
                }
            });
        }
    });
    #[cfg(target_os = "windows")]
    let on_power_rescan: Arc<dyn Fn() + Send + Sync> = Arc::new({
        let worker = worker.clone();
        let items = items.clone();
        let refresh = refresh.clone();
        let cfg = cfg.clone();
        let handle = handle.clone();
        move || {
            // Вызывается из wndproc-потока (после 2 c задержки) — планируем rescan
            // в event loop. Мониторы могли сменить режим после сна/смены разрешения.
            let worker = worker.clone();
            let items = items.clone();
            let refresh = refresh.clone();
            let cfg = cfg.clone();
            let handle = handle.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let cfg_snap = cfg.lock().unwrap_or_else(|p| p.into_inner()).clone();
                handle.spawn(async move {
                    let result = worker.list_monitors().await;
                    let _ = slint::invoke_from_event_loop(move || match result {
                        Ok(monitors) => {
                            rebuild_items(
                                &mut items.lock().unwrap_or_else(|p| p.into_inner()),
                                &monitors,
                                &cfg_snap,
                            );
                            refresh();
                            tracing::info!("power/display rescan: {} monitor(s)", monitors.len());
                        }
                        Err(e) => tracing::warn!(error = %e, "power/display rescan failed"),
                    });
                });
            });
        }
    });
    #[cfg(target_os = "windows")]
    let ensure_flyout_decor: Arc<dyn Fn() + Send + Sync> = Arc::new({
        let done = flyout_dwm_done.clone();
        let on_hide = on_hide_focus.clone();
        let on_power_rescan = on_power_rescan.clone();
        let flyout_weak = flyout.as_weak();
        move || {
            let dark = flyout_weak
                .upgrade()
                .map(|f| f.get_theme() == 0)
                .unwrap_or(true);
            if let Some(hwnd) = win_native::find_hwnd_by_title("LumaRust") {
                win_native::apply_flyout_dwm(hwnd, dark);
                // Toolwindow+topmost применяем КАЖДЫЙ показ: winit асинхронно ставит
                // WS_EX_APPWINDOW после show (окно становится app-window с кнопкой в таскбаре),
                // поэтому один-shot патч затирается. Плюс отложенный re-apply (250ms),
                // чтобы перебить асинхронный winit-reset стилей.
                win_native::make_flyout_toolwindow_topmost(hwnd);
                // HWND — struct(*mut c_void), не Send; для потока конвертируем через usize.
                let h2 = hwnd.0 as usize;
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    win_native::set_toolwindow_style_early(windows::Win32::Foundation::HWND(
                        h2 as *mut _,
                    ));
                });
            }
            // Subclass — один-shot (не пересубклассивать тот же HWND).
            if !done.swap(true, std::sync::atomic::Ordering::SeqCst) {
                if let Some(hwnd) = win_native::find_hwnd_by_title("LumaRust") {
                    win_native::subclass_hide_on_focus_loss(
                        hwnd,
                        on_hide.clone(),
                        on_power_rescan.clone(),
                    );
                }
            }
        }
    });

    // --- Windows: toolwindow flyout, autostart, трей + hotkey'и ---
    #[cfg(target_os = "windows")]
    {
        if cfg_lock(&cfg).autostart {
            if let Err(e) = win_native::set_autostart(true) {
                tracing::warn!(error = %e, "autostart registry write failed");
            }
        }

        // Трей + глобальные hotkey'и: отдельные Win32-потоки.
        let handle_tray = handle.clone();
        let on_toggle: Arc<dyn Fn() + Send + Sync> = Arc::new({
            let flyout_weak = flyout.as_weak();
            let decor = ensure_flyout_decor.clone();
            move || {
                let fw = flyout_weak.clone();
                let decor = decor.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(f) = fw.upgrade() {
                        let win = f.window();
                        if win.is_visible() {
                            tracing::info!("flyout_hide: toggled hidden");
                            let _ = win.hide();
                        } else {
                            let scale = win.scale_factor();
                            let psize = win.size(); // PhysicalSize — уже в физических пикселях.
                            let phys_w = psize.width as i32;
                            let phys_h = psize.height as i32;
                            let _ = win.show();
                            // DWM corner+dark+border + toolwindow + subclass — один раз.
                            decor();
                            if let Some(hwnd) = win_native::find_hwnd_by_title("LumaRust") {
                                let (x, y) =
                                    win_native::flyout_position_near_taskbar(hwnd, phys_w, phys_h);
                                win_native::show_flyout_window(hwnd, x, y, phys_w, phys_h);
                            }
                            tracing::info!(scale, phys_w, phys_h, "flyout_show: toggled shown");
                        }
                    }
                });
            }
        });
        // QA: принудительно показать flyout (не toggle) + активировать, чтобы
        // focus-loss subclass не скрыл окно сразу после показа.
        let on_force_flyout: Arc<dyn Fn() + Send + Sync> = Arc::new({
            let flyout_weak = flyout.as_weak();
            let decor = ensure_flyout_decor.clone();
            move || {
                let fw = flyout_weak.clone();
                let decor = decor.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(f) = fw.upgrade() {
                        let win = f.window();
                        let psize = win.size();
                        let phys_w = psize.width as i32;
                        let phys_h = psize.height as i32;
                        let _ = win.show();
                        decor();
                        if let Some(hwnd) = win_native::find_hwnd_by_title("LumaRust") {
                            let (x, y) =
                                win_native::flyout_position_near_taskbar(hwnd, phys_w, phys_h);
                            win_native::show_flyout_window(hwnd, x, y, phys_w, phys_h);
                            win_native::set_foreground(hwnd);
                        }
                        tracing::info!(phys_w, phys_h, "flyout_force_show: shown + foreground");
                    }
                });
            }
        });
        // QA: программно эмитировать night-toggled (как клик по пилюле «Ночь»).
        let on_night: Arc<dyn Fn() + Send + Sync> = Arc::new({
            let flyout_weak = flyout.as_weak();
            move || {
                let fw = flyout_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(f) = fw.upgrade() {
                        // Как в .slint: night-active = !night-active; night-toggled();
                        let next = !f.get_night_active();
                        f.set_night_active(next);
                        f.invoke_night_toggled();
                        tracing::info!(night = next, "qa: night-toggled emitted");
                    }
                });
            }
        });
        // QA: реальный OS-клик (SetCursorPos + mouse_event) по пилюле «Ночь» —
        // идёт через полный путь WM_LBUTTONUP -> flyout_wndproc -> CallWindowProcW
        // -> winit -> dispatch -> night-toggled -> refresh() -> show_flyout_window.
        // Воспроизводит краш RefCell (борроу wndproc через CallWindowProcW).
        let on_night_click: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = slint::invoke_from_event_loop(move || {
                win_native::qa_click_flyout_pill();
            });
        });
        let on_change_tray: Arc<dyn Fn() + Send + Sync> = Arc::new(move || notifier.fire());
        let (inc, dec, rst) = {
            let c = cfg_lock(&cfg);
            (
                c.hotkeys.increase.clone(),
                c.hotkeys.decrease.clone(),
                c.hotkeys.reset.clone(),
            )
        };
        let (_hk_join, controller) = monitor_core::windows::hotkeys::spawn(
            backend.clone(),
            handle_tray.clone(),
            &inc,
            &dec,
            &rst,
            on_change_tray.clone(),
        );
        *hotkeys_ctrl.lock().unwrap_or_else(|p| p.into_inner()) = Some(controller);
        let on_exit: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {
            let _ = slint::quit_event_loop();
        });
        // Пункт меню Settings: ленивое создание + показать окно настроек.
        let on_settings: Arc<dyn Fn() + Send + Sync> = Arc::new({
            let settings_slot = settings_slot.clone();
            let make_settings = make_settings.clone();
            let flyout_weak = flyout.as_weak();
            move || {
                let slot = settings_slot.clone();
                let mk = make_settings.clone();
                let fw = flyout_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let mut g = slot.lock().unwrap_or_else(|p| p.into_inner());
                    if g.is_none() {
                        *g = Some(mk());
                    }
                    if let Some(s) = g.as_ref() {
                        tracing::info!("tray menu: show settings");
                        // Блок 4: скрыть flyout + центрировать Settings на мониторе курсора.
                        #[cfg(target_os = "windows")]
                        if let Some(f) = fw.upgrade() {
                            let _ = f.window().hide();
                        }
                        let _ = s.window().show();
                        #[cfg(target_os = "windows")]
                        if let Some(hwnd) = win_native::find_settings_hwnd() {
                            let dark = s.get_theme() == 0;
                            let mica = win_native::apply_settings_dwm(hwnd, dark);
                            s.set_mica(mica);
                            win_native::apply_settings_popup_full(hwnd);
                            if !SETTINGS_SUBCLASSED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                win_native::subclass_settings_popup(hwnd);
                            }
                        }
                        // Отложенный re-find HWND: сразу после show() заголовок Slint ещё
                        // не установлен → find_settings_hwnd может вернуть None. Пере-ищем
                        // с задержками (когда заголовок/SetWindowPos settled) и пере-применим.
                        std::thread::spawn(|| {
                            for ms in [150u64, 600, 1500] {
                                std::thread::sleep(std::time::Duration::from_millis(ms));
                                if let Some(hwnd) = win_native::find_settings_hwnd() {
                                    win_native::apply_settings_popup_full(hwnd);
                                    if !SETTINGS_SUBCLASSED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                        win_native::subclass_settings_popup(hwnd);
                                    }
                                }
                            }
                        });
                    }
                });
            }
        });
        // Пункт меню Rescan: пересканировать мониторы + обновить flyout.
        let on_rescan: Arc<dyn Fn() + Send + Sync> = Arc::new({
            let worker_r = worker.clone();
            let items_r = items.clone();
            let refresh_r = refresh.clone();
            let cfg_r = cfg.clone();
            let handle_r = handle.clone();
            let flyout_weak = flyout.as_weak();
            move || {
                let worker = worker_r.clone();
                let items = items_r.clone();
                let refresh = refresh_r.clone();
                let cfg_snap = cfg_r.lock().unwrap_or_else(|p| p.into_inner()).clone();
                let fw = flyout_weak.clone();
                let handle = handle_r.clone();
                handle.spawn(async move {
                    let result = worker.list_monitors().await;
                    let _ = slint::invoke_from_event_loop(move || match result {
                        Ok(monitors) => {
                            rebuild_items(
                                &mut items.lock().unwrap_or_else(|p| p.into_inner()),
                                &monitors,
                                &cfg_snap,
                            );
                            refresh();
                            if let Some(f) = fw.upgrade() {
                                f.set_status_text(
                                    status_found(&cfg_snap.language, monitors.len()).into(),
                                );
                            }
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "tray rescan failed");
                        }
                    });
                });
            }
        });
        // Блок 3: lazy-окно TrayMenu + колбэк ПКМ по иконке трея (Slint-меню
        // вместо Win32 TrackPopupMenu). Меню создаётся при первом ПКМ, позиционируется
        // у курсора (above-left, clamp в экран), auto-hide на клик/Esc/потерю фокуса.
        let menu_slot: Arc<SendSync<Mutex<Option<TrayMenu>>>> =
            Arc::new(SendSync(Mutex::new(None)));
        // Меню-окно переиспользуется (тот же HWND), поэтому subclass'нуть wndproc
        // нужно ОДИН раз: повторный SetWindowLongPtrW(GWLP_WNDPROC) сохранит orig =
        // наш же menu_wndproc → рекурсивный CallWindowProcW → краш (user32 AV).
        let menu_subclassed: Arc<std::sync::atomic::AtomicBool> =
            Arc::new(std::sync::atomic::AtomicBool::new(false));
        let on_context_menu: Arc<dyn Fn(i32, i32) + Send + Sync> = Arc::new({
            let menu_slot = menu_slot.clone();
            let menu_subclassed = menu_subclassed.clone();
            let flyout_weak = flyout.as_weak();
            let on_toggle = on_toggle.clone();
            let on_settings = on_settings.clone();
            let on_rescan = on_rescan.clone();
            let on_exit = on_exit.clone();
            let cfg_m = cfg.clone();
            move |cx, cy| {
                let slot = menu_slot.clone();
                let msub = menu_subclassed.clone();
                let fw = flyout_weak.clone();
                let ot = on_toggle.clone();
                let os = on_settings.clone();
                let or = on_rescan.clone();
                let ox = on_exit.clone();
                let cfg_c = cfg_m.clone();
                let opr = on_power_rescan.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let mut g = slot.lock().unwrap_or_else(|p| p.into_inner());
                    if g.is_none() {
                        let m = TrayMenu::new().expect("TrayMenu::new failed");
                        // Ранний toolwindow-патч меню (до первого show) — нет кнопки в таскбаре.
                        #[cfg(target_os = "windows")]
                        if let Some(mhwnd) = win_native::find_menu_hwnd() {
                            win_native::set_toolwindow_style_early(mhwnd);
                        }
                        let hide: Arc<dyn Fn() + Send + Sync> = Arc::new({
                            let mw = m.as_weak();
                            move || {
                                if let Some(mm) = mw.upgrade() {
                                    let _ = mm.window().hide();
                                }
                            }
                        });
                        m.on_toggle_clicked({
                            let hide = hide.clone();
                            move || {
                                ot();
                                hide();
                            }
                        });
                        m.on_rescan_clicked({
                            let hide = hide.clone();
                            move || {
                                or();
                                hide();
                            }
                        });
                        m.on_settings_clicked({
                            let hide = hide.clone();
                            move || {
                                os();
                                hide();
                            }
                        });
                        m.on_quit_clicked({
                            let hide = hide.clone();
                            move || {
                                ox();
                                hide();
                            }
                        });
                        m.on_esc_pressed({
                            let hide = hide.clone();
                            move || {
                                hide();
                            }
                        });
                        *g = Some(m);
                    }
                    if let Some(m) = g.as_ref() {
                        let win = m.window();
                        let scale = win.scale_factor();
                        let phys_w = (200.0 * scale) as i32;
                        let phys_h = (152.0 * scale) as i32;
                        // Меню открывается above-left от курсора (трей у нижнего края).
                        let x = (cx - phys_w).max(0);
                        let y = (cy - phys_h).max(0);
                        let visible = fw
                            .upgrade()
                            .map(|f| f.window().is_visible())
                            .unwrap_or(false);
                        m.set_flyout_visible(visible);
                        let theme = theme_from_pref(&cfg_lock(&cfg_c).theme);
                        m.set_theme(theme);
                        // Глобалы L10n/Theme — свой instанс на window-root меню:
                        // обновляем язык + акцент при каждом показе.
                        let lang_pref = cfg_lock(&cfg_c).language.clone();
                        m.global::<L10n>().set_ru(language_is_russian(&lang_pref));
                        #[cfg(target_os = "windows")]
                        set_theme_global(m.global::<Theme>(), theme);
                        let _ = win.show();
                        if let Some(hwnd) = win_native::find_menu_hwnd() {
                            let dark = theme == 0;
                            win_native::apply_flyout_dwm(hwnd, dark);
                            win_native::make_flyout_toolwindow_topmost(hwnd);
                            let hide_cb: Arc<dyn Fn() + Send + Sync> = Arc::new({
                                let mw = m.as_weak();
                                move || {
                                    if let Some(mm) = mw.upgrade() {
                                        let _ = mm.window().hide();
                                    }
                                }
                            });
                            // Subclass'нуть wndproc меню только один раз (окно переиспользуется).
                            if !msub.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                win_native::subclass_menu_hide_on_focus_loss(
                                    hwnd,
                                    hide_cb,
                                    opr.clone(),
                                );
                            }
                            win_native::show_menu_window(hwnd, x, y, phys_w, phys_h);
                        }
                    }
                });
            }
        });
        // QA IPC: TCP-слушатель команд `--ui-show` от отдельного процесса-клиента.
        {
            let of = on_force_flyout.clone();
            let os = on_settings.clone();
            let ocm = on_context_menu.clone();
            let on = on_night.clone();
            let onc = on_night_click.clone();
            let slot = settings_slot.clone();
            std::thread::spawn(move || {
                use std::io::{Read, Write};
                let listener = match std::net::TcpListener::bind(("127.0.0.1", UI_SHOW_PORT)) {
                    Ok(l) => l,
                    Err(e) => {
                        tracing::warn!(error = %e, port = UI_SHOW_PORT, "ui-show listener bind failed");
                        return;
                    }
                };
                tracing::info!(port = UI_SHOW_PORT, "ui-show listener ready");
                for stream in listener.incoming() {
                    let Ok(mut s) = stream else { continue };
                    let mut buf = [0u8; 64];
                    let n = match s.read(&mut buf) {
                        Ok(n) => n,
                        Err(_) => continue,
                    };
                    let target = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                    let res = dispatch_ui_target(
                        &target,
                        of.clone(),
                        os.clone(),
                        ocm.clone(),
                        on.clone(),
                        onc.clone(),
                        slot.clone(),
                    );
                    let _ = writeln!(s, "{}", if res.is_ok() { "ok" } else { "err" });
                }
            });
        }
        let _tray_handle = monitor_core::windows::tray::spawn(
            backend.clone(),
            handle_tray,
            on_toggle,
            on_settings,
            on_rescan,
            on_change_tray,
            on_exit,
            on_context_menu,
        );
        tracing::info!("tray created + global hotkeys started");
    }

    // Panic hook: восстановить gamma LUT, скрыть оверлеи и записать панику в лог.
    let panic_backend = backend.clone();
    std::panic::set_hook(Box::new(move |info| {
        panic_backend.reset_software();
        write_panic_to_log(info);
    }));

    // Закрытие окна (крестик/Esc) — скрывать, а не завершать процесс; реальный
    // выход только через Quit в меню трея.
    {
        let fw = flyout.as_weak();
        flyout.window().on_close_requested(move || {
            tracing::info!("flyout close requested -> hide");
            let _ = fw.upgrade().map(|f| f.window().hide());
            slint::CloseRequestResponse::HideWindow
        });
    }

    // Первый показ flyout: таймер внутри event loop (100 мс), чтобы winit успел
    // завершить начальную раскладку и размер окна был реальным (не 0×0).
    #[cfg(target_os = "windows")]
    {
        let flyout_timer = flyout.as_weak();
        let decor = ensure_flyout_decor.clone();
        let _ = slint::invoke_from_event_loop(move || {
            slint::Timer::single_shot(std::time::Duration::from_millis(100), move || {
                if let Some(f) = flyout_timer.upgrade() {
                    let win = f.window();
                    let scale = win.scale_factor();
                    let psize = win.size(); // PhysicalSize — уже в физических пикселях.
                    let phys_w = psize.width as i32;
                    let phys_h = psize.height as i32;
                    if let Err(e) = win.show() {
                        tracing::error!(error = %e, "flyout show failed");
                        return;
                    }
                    // DWM corner+dark+border + toolwindow + subclass — один раз после show.
                    decor();
                    if let Some(hwnd) = win_native::find_hwnd_by_title("LumaRust") {
                        let (x, y) = win_native::flyout_position_near_taskbar(hwnd, phys_w, phys_h);
                        win_native::show_flyout_window(hwnd, x, y, phys_w, phys_h);
                    }
                    tracing::info!(
                        scale,
                        phys_w,
                        phys_h,
                        "flyout shown near taskbar on startup"
                    );
                }
            });
        });
    }
    #[cfg(not(target_os = "windows"))]
    flyout.show()?;

    tracing::info!("entering event loop");
    slint::run_event_loop_until_quit()?;
    tracing::info!("event loop exited: quit requested (tray Quit / quit_event_loop)");

    // Грациф-завершение: остановить задачи воркера.
    handle.block_on(worker.shutdown());
    Ok(())
}

/// Путь к файлу лога: %LOCALAPPDATA%\LumaRust\lumarust.log (иначе — temp).
fn log_file_path() -> std::path::PathBuf {
    #[cfg(target_os = "windows")]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return std::path::PathBuf::from(local)
            .join("LumaRust")
            .join("lumarust.log");
    }
    std::env::temp_dir().join("lumarust.log")
}

/// Инициализация логирования: файл %LOCALAPPDATA%\LumaRust\lumarust.log (+ stderr).
/// Вызывается в самом начале main(), до парсинга аргументов и до всякой инициализации.
fn init_logging() {
    let log_path = log_file_path();
    if let Some(parent) = log_path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("failed to create log dir {}: {e}", parent.display());
        }
    }
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        Ok(file) => {
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::sync::Mutex::new(file))
                .with_ansi(false)
                .init();
        }
        Err(e) => {
            eprintln!(
                "failed to open log file {}: {e}; logging to stderr only",
                log_path.display()
            );
            tracing_subscriber::fmt().with_env_filter(filter).init();
        }
    }
    tracing::info!(log = %log_path.display(), "logging initialised");
}

/// Записать панику (payload + backtrace) в файл лога и stderr.
fn write_panic_to_log(info: &std::panic::PanicHookInfo<'_>) {
    let payload = info.payload();
    let msg = if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        format!("{payload:?}")
    };
    let backtrace = std::backtrace::Backtrace::capture();
    let text = format!("[panic] {msg}\n{backtrace}\n");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file_path())
    {
        use std::io::Write;
        let _ = f.write_all(text.as_bytes());
    }
    eprintln!("{text}");
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| write_panic_to_log(info)));
}

/// Порт TCP-моста команд `--ui-show` (клиент-процесс -> запущенный GUI).
const UI_SHOW_PORT: u16 = 47831;

/// Разобрать цель `--ui-show` и показать соответствующее окно в GUI.
#[cfg(target_os = "windows")]
fn dispatch_ui_target(
    target: &str,
    on_force_flyout: Arc<dyn Fn() + Send + Sync>,
    on_settings: Arc<dyn Fn() + Send + Sync>,
    on_context_menu: Arc<dyn Fn(i32, i32) + Send + Sync>,
    on_night: Arc<dyn Fn() + Send + Sync>,
    on_night_click: Arc<dyn Fn() + Send + Sync>,
    settings_slot: Arc<SendSync<Mutex<Option<Settings>>>>,
) -> anyhow::Result<()> {
    match target {
        "flyout" => {
            // QA: закрепить flyout (без автоскрытия по потере фокуса) и показать.
            win_native::set_qa_flyout_pin(true);
            on_force_flyout();
        }
        "night" => {
            // QA: эмитировать night-toggled (клик «Ночь / Sub-Zero») с закреплённым flyout.
            win_native::set_qa_flyout_pin(true);
            on_force_flyout();
            on_night();
        }
        "night-click" => {
            // QA: синтетический клик по пилюле (полный dispatch-путь реального клика).
            win_native::set_qa_flyout_pin(true);
            on_force_flyout();
            on_night_click();
        }
        "tray-menu" => {
            let (cx, cy) = win_native::cursor_pos();
            on_context_menu(cx, cy);
        }
        t if t.starts_with("settings:") => {
            let tab: i32 = t["settings:".len()..]
                .parse()
                .with_context(|| format!("invalid settings tab: {t}"))?;
            on_settings();
            let slot = settings_slot.clone();
            slint::invoke_from_event_loop(move || {
                if let Some(s) = slot.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                    s.set_tab(tab);
                }
            })
            .context("invoke_from_event_loop failed")?;
        }
        other => anyhow::bail!("unknown --ui-show target: {other}"),
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    init_logging();
    // Принудительный backtrace при панике (иначе в логе только "disabled backtrace").
    if std::env::var("RUST_BACKTRACE").is_err() {
        std::env::set_var("RUST_BACKTRACE", "full");
    }
    install_panic_hook();

    tracing::info!("main start");
    let cli = Cli::parse();
    tracing::info!("args parsed");
    if cli.diagnose {
        // Диагностика: пишем отчёт в %LOCALAPPDATA%\LumaRust\diagnose.txt, GUI не запускаем.
        tracing::info!("diagnose mode");
        return run_diagnose();
    }
    if let Some(target) = cli.ui_show.as_deref() {
        // QA-режим: команда уже запущенному GUI показать окно; свой GUI не создаём.
        use std::io::{Read, Write};
        tracing::info!(%target, port = UI_SHOW_PORT, "ui-show: connecting to running GUI");
        let mut s =
            std::net::TcpStream::connect(("127.0.0.1", UI_SHOW_PORT)).with_context(|| {
                format!("connect to running GUI at 127.0.0.1:{UI_SHOW_PORT} (is LumaRust running?)")
            })?;
        writeln!(s, "{target}")?;
        s.flush()?;
        let mut resp = String::new();
        s.read_to_string(&mut resp)?;
        println!("ui-show {target}: {}", resp.trim());
        return Ok(());
    }
    if let Some(req) = request_from_cli(&cli)? {
        // Консольный режим: Slint UI не запускаем.
        tracing::info!("cli mode: dispatching request");
        return run_cli(req);
    }
    run_gui(&cli)
}

/// `--diagnose`: полный отчёт об обнаружении мониторов в
/// `%LOCALAPPDATA%\LumaRust\diagnose.txt` + краткая сводка в консоль.
fn run_diagnose() -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    attach_parent_console();

    let report = {
        #[cfg(target_os = "windows")]
        {
            monitor_core::diagnose_report()
        }
        #[cfg(not(target_os = "windows"))]
        {
            // На не-Windows реального DDC/CI нет — отчёт строится по MockBackend.
            let backend = monitor_core::mock::MockBackend::new();
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let monitors = rt.block_on(backend.list_monitors()).unwrap_or_default();
            let mut s = String::from("LumaRust --diagnose (non-Windows, MockBackend)\n");
            s.push_str(&format!("[Backend list] {} monitor(s)\n", monitors.len()));
            for m in &monitors {
                s.push_str(&format!(
                    "  {:<44} {:<16} {:>4}%  {}\n",
                    m.id.0,
                    format!("{:?}", m.backend_kind).to_lowercase(),
                    m.current_brightness,
                    m.name
                ));
            }
            s
        }
    };

    let dir = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("."));
    let dir = dir.join("LumaRust");
    std::fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
    let path = dir.join("diagnose.txt");
    std::fs::write(&path, &report)
        .with_context(|| format!("failed to write {}", path.display()))?;

    println!("diagnostic report written to {}", path.display());
    // Краткая сводка: число строк отчёта.
    println!("{}", report.lines().count());
    Ok(())
}
