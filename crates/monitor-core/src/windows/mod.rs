//! Реальный Windows-backend: DDC/CI (dxva2), WMI `root\wmi`, HDR SDR white level.
//!
//! Весь Win32-код изолирован в подмодулях [`ddc`], [`display`], [`wmi`] и обёрнут
//! в `tokio::task::spawn_blocking`, чтобы не блокировать async-рантайм. Unsafe-участок
//! минимален и сосредоточен в тонких RAII-обёртках.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::task;

use crate::backend::{BackendError, MonitorBackend};
use crate::models::{BackendKind, BrightnessRange, ConnectionType, MonitorId, MonitorInfo};

mod ddc;
mod display;
mod gamma;
pub mod hotkeys;
mod overlay;
pub mod tray;
mod wmi;

pub use gamma::GammaBackend;
pub use overlay::{OverlayCmd, OverlayManager};

/// Бэкенд поверх реальных Win32-вызовов (DDC/CI + WMI + SDR white level +
/// программное затемнение: overlay / gamma ramp).
pub struct WindowsBackend {
    /// Программные оверлеи (выделенный Win32-поток с message loop).
    overlay: Arc<OverlayManager>,
    /// Gamma ramp (SetDeviceGammaRamp, SDR only) per-monitor.
    gamma: Arc<GammaBackend>,
    /// Мониторы с включённым gamma ramp (device_path `\\.\DISPLAYn` или полный id).
    /// Interior mutability: переключение из Settings-UI без `&mut self`.
    gamma_devices: Mutex<HashSet<String>>,
    /// Sub-Zero: при яркости 0 дополнительно затемняем оверлеем ниже аппаратного 0%.
    sub_zero: AtomicBool,
    /// Кэш яркости программных оверлеев (аппаратно не читается).
    software_brightness: Arc<Mutex<HashMap<String, u8>>>,
}

impl std::fmt::Debug for WindowsBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowsBackend")
            .field("sub_zero", &self.sub_zero.load(Ordering::Relaxed))
            .field(
                "gamma_devices",
                &self.gamma_devices.lock().unwrap_or_else(|p| p.into_inner()),
            )
            .finish_non_exhaustive()
    }
}

impl WindowsBackend {
    pub fn new() -> Self {
        Self {
            overlay: Arc::new(OverlayManager::new()),
            gamma: Arc::new(GammaBackend::new()),
            gamma_devices: Mutex::new(HashSet::new()),
            sub_zero: AtomicBool::new(false),
            software_brightness: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Включить gamma ramp для мониторов из конфига (id или device_path).
    pub fn set_gamma_devices(&self, devices: HashSet<String>) {
        let mut guard = self.gamma_devices.lock().unwrap_or_else(|p| p.into_inner());
        guard.clear();
        guard.extend(devices);
    }

    /// Переключить gamma ramp одного монитора (Settings → "Gamma LUT").
    pub fn set_gamma_device(&self, id: &str, on: bool) {
        let mut guard = self.gamma_devices.lock().unwrap_or_else(|p| p.into_inner());
        if on {
            guard.insert(id.to_owned());
        } else {
            guard.remove(id);
        }
    }

    /// Включить/выключить sub-zero затемнение.
    pub fn set_sub_zero(&self, on: bool) {
        self.sub_zero.store(on, Ordering::Relaxed);
    }

    fn cached_brightness(&self, id: &str) -> Option<u8> {
        self.software_brightness
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(id)
            .copied()
    }

    fn cache_brightness(&self, id: &str, value: u8) {
        self.software_brightness
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.to_owned(), value);
    }

    fn cached_brightness_map(&self) -> HashMap<String, u8> {
        self.software_brightness
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// Wide (UTF-16) буфер -> String до первого NUL.
pub(crate) fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Конвертировать Win32-код ошибки (`GetLastError`) в `Error`.
///
/// Сырой код нельзя класть в `HRESULT` напрямую: Win32-ошибки должны проходить
/// через `HRESULT_FROM_WIN32`, т.е. получать флаг `0x8007xxxx` (facility Win32).
/// `WIN32_ERROR::to_hresult()` делает это корректно (`(code & 0xFFFF) | 0x80070000`).
pub(crate) fn win32_error(code: i32) -> windows::core::Error {
    windows::core::Error::from(windows::Win32::Foundation::WIN32_ERROR(code as u32))
}

fn backend_io<E: std::fmt::Display>(e: E) -> BackendError {
    BackendError::Io(e.to_string())
}

/// Нормализация аппаратного значения яркости (0..=max) в 0..=100.
fn normalize(raw: u32, max: u32) -> u8 {
    if max == 0 {
        return 0;
    }
    ((raw.saturating_mul(100)) / max).min(100) as u8
}

/// Обратно: 0..=100 в аппаратное значение 0..=max.
fn denormalize(value: u8, max: u32) -> u32 {
    (value as u32 * max) / 100
}

fn split_id(id: &str) -> Option<(&str, &str)> {
    id.split_once('|')
}

fn not_found(id: &str) -> BackendError {
    BackendError::NotFound(id.to_string())
}

/// Изменить яркость всех мониторов на `delta` (кламп 0..=100).
/// Используется глобальными hotkey'ами и tray-меню.
pub(crate) async fn adjust_all(backend: &Arc<dyn MonitorBackend>, delta: i8) {
    let monitors = match backend.list_monitors().await {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(%e, "adjust_all: list_monitors failed");
            return;
        }
    };
    // Дедупликация warn'ов: часть DDC/CI-мониторов (напр. eDP-панель, не отвечающая
    // на MCCS) валит set_brightness при каждой调节 — шумим warn'ом только один раз
    // на monitor id, остальные переводим в debug!.
    static ADJUST_WARNED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    let warned =
        ADJUST_WARNED.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    for m in &monitors {
        let cur = m.current_brightness as i8;
        let next = (cur + delta).clamp(0, 100) as u8;
        if let Err(e) = backend.set_brightness(&m.id, next).await {
            let mut w = warned.lock().unwrap_or_else(|p| p.into_inner());
            if w.insert(m.id.0.clone()) {
                tracing::warn!(%e, id = %m.id.0, "adjust_all: set_brightness failed (once per monitor)");
            } else {
                tracing::debug!(%e, id = %m.id.0, "adjust_all: set_brightness failed (suppressed)");
            }
        }
    }
}

/// Собрать список мониторов: DDC/CI + WMI, с дедупликацией встроенных панелей.
fn list_monitors_blocking() -> Result<Vec<MonitorInfo>, BackendError> {
    // DDC/CI может не ответить вовсе (dxva2 недоступен, нет MCCS-мониторов) —
    // изолируем ошибку и продолжаем со WMI/SDR/overlay, а не роняем весь список.
    let ddcci = match unsafe { ddc::enumerate() } {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "DDC/CI enumerate failed; continuing with WMI/SDR/overlay");
            Vec::new()
        }
    };
    // WMI может отсутствовать на десктопах без встроенной панели — не фатально.
    let wmi_list = match unsafe { wmi::enumerate_wmi_brightness() } {
        Ok(v) => v,
        Err(e) => {
            // RPC_E_TOO_LATE (0x80010119) и WBEM_E_NOT_SUPPORTED (0x8004100C) — норма
            // на десктопах без встроенной панели / при повторной COM-инициализации;
            // не шумим warn'ом, только debug!.
            let code = e.code().0 as u32;
            if code == 0x8001_0119 || code == 0x8004_100C {
                tracing::debug!(error = %e, "WMI enumerate unsupported (desktop/no builtin panel)");
            } else {
                tracing::warn!(error = %e, "WMI enumerate failed");
            }
            Vec::new()
        }
    };
    let wmi_upper: Vec<String> = wmi_list
        .iter()
        .map(|m| m.instance_name.to_uppercase())
        .collect();

    let mut result: Vec<MonitorInfo> = Vec::new();

    for mon in ddcci {
        // Дедупликация DDC/CI ↔ WMI. Встроенная панель часто видна обоими способами;
        // чтобы не дублировать её в списке, склеиваем пару по EDID product code:
        // DDC/CI-монитор, чей product code встречается в InstanceName WMI-панели, —
        // та же физическая панель и управляется через WMI.
        //
        // Два одинаковых внешних монитора одной модели НЕ склеиваются: у них разные
        // device_path, и они не встречаются в WMI (`WmiMonitorBrightness` существует
        // только для встроенных панелей), поэтому оба остаются в списке как DDC/CI.
        let code_hex = mon.edid_product_code.map(|c| format!("{:04X}", c));
        let is_wmi_panel = code_hex
            .as_deref()
            .is_some_and(|code| wmi_upper.iter().any(|inst| inst.contains(code)));
        if is_wmi_panel {
            continue;
        }

        let max = mon.max.max(1);
        // Приоритет friendly-name (DisplayConfig/EDID-модель) над физическим
        // описанием: "Dell U2720Q" полезнее "Generic PnP Monitor".
        let name = if !mon.friendly_name.is_empty() {
            mon.friendly_name.clone()
        } else if !mon.description.is_empty() {
            mon.description.clone()
        } else {
            "Monitor".to_string()
        };

        result.push(MonitorInfo {
            id: MonitorId::new(mon.id.clone()),
            name,
            connection: ConnectionType::DdcCi,
            range: BrightnessRange {
                min: 0,
                max: max.min(255) as u8,
            },
            current_brightness: normalize(mon.current, max),
            supported_vcp_codes: vec![ddc::BRIGHTNESS_VCP, ddc::CONTRAST_VCP],
            needs_normalization: max != 100,
            backend_kind: BackendKind::Hardware,
        });
    }

    for w in wmi_list {
        result.push(MonitorInfo {
            id: MonitorId::new(format!("wmi|{}", w.instance_name)),
            name: wmi_display_name(&w.instance_name),
            connection: ConnectionType::Wmi,
            range: BrightnessRange { min: 0, max: 100 },
            current_brightness: w.current_brightness,
            supported_vcp_codes: vec![],
            needs_normalization: false,
            backend_kind: BackendKind::Hardware,
        });
    }

    // HDR-панели с SDR white level (DisplayConfig), если не покрыты DDC/CI.
    let displays = unsafe { display::enumerate_displays() }.unwrap_or_default();
    let ddcci_paths: Vec<String> = result
        .iter()
        .filter(|m| m.connection == ConnectionType::DdcCi)
        .filter_map(|m| m.id.0.strip_prefix("ddcci|").map(str::to_string))
        .collect();
    // Активные HMONITOR (EnumDisplayMonitors). У такого дисплея работает [SW]-оверлей
    // (программное затемнение через gamma/alpha), а SDR white level на внешних SDR-
    // панелях — no-op: GET_SDR_WHITE_LEVEL возвращает дефолт (~1000 нит), а
    // SetSdrWhiteLevel ничего реально не меняет. Поэтому SDR оставляем только для
    // дисплеев без хендла (виртуальные/headless); у остальных non-DDC/CI дисплеев
    // приоритет — [SW]-оверлей (тот режим, в котором монитор работал раньше).
    let handle_gdi: Vec<String> = unsafe { display::enumerate_monitor_handles() }
        .iter()
        .filter_map(|h| unsafe { display::monitor_info_ex(*h).map(|(sz, _)| sz) })
        .collect();
    for d in displays {
        if ddcci_paths.iter().any(|p| p == &d.device_path) {
            continue;
        }
        // Дедуп по viewGdiDeviceName: ddcci-id использует szDevice (`\\.\DISPLAY1`),
        // а SDR device_path — DisplayConfig-путь (`\\?\DISPLAY#SKG32C5#...`). Это
        // тот же физический дисплей; не дублируем, если уже покрыт DDC/CI.
        if !d.gdi_device_name.is_empty() && ddcci_paths.iter().any(|p| p == &d.gdi_device_name) {
            continue;
        }
        // Дисплей с активным HMONITOR уйдёт в [SW]-оверлей (list_monitors_with_overlay),
        // не дублируем его SDR-записью.
        if !d.gdi_device_name.is_empty() && handle_gdi.iter().any(|h| h == &d.gdi_device_name) {
            continue;
        }
        // get_sdr_white_level отвечает только на HDR-панелях; SDR-мониторы отсеиваются.
        let level = match unsafe { display::get_sdr_white_level(&d) } {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(
                    device = %d.device_path,
                    error = %e,
                    "get_sdr_white_level failed (не HDR-панель или DisplayConfig недоступен)"
                );
                continue;
            }
        };
        let name = if !d.friendly_name.is_empty() {
            d.friendly_name.clone()
        } else {
            d.device_path.clone()
        };
        result.push(MonitorInfo {
            id: MonitorId::new(format!("sdr|{}", d.device_path)),
            name,
            connection: ConnectionType::SdrWhiteLevel,
            range: BrightnessRange { min: 0, max: 100 },
            current_brightness: normalize(level, 1000),
            supported_vcp_codes: vec![],
            needs_normalization: true,
            backend_kind: BackendKind::Hardware,
        });
    }

    tracing::info!(
        count = result.len(),
        "list_monitors_blocking: hardware monitors collected"
    );
    for m in &result {
        tracing::info!(
            name = %m.name,
            ?m.backend_kind,
            brightness = m.current_brightness,
            id = %m.id.0,
            "hardware monitor"
        );
    }
    Ok(result)
}

/// Список мониторов + программные оверлеи для дисплеев без аппаратного управления.
///
/// Источник дисплеев для `[SW]`-фолбэка — `EnumDisplayMonitors` (надёжнее
/// `QueryDisplayConfig`: работает даже когда DisplayConfig не отвечает). Каждый
/// активный `HMONITOR`, не покрытый DDC/CI / WMI / SDR, обязательно попадает в
/// список как `BackendKind::SoftwareOverlay` — на системе с подключённым
/// дисплеем `list_monitors()` не должен возвращать пустой список.
fn list_monitors_with_overlay(
    cache: HashMap<String, u8>,
) -> Result<Vec<MonitorInfo>, BackendError> {
    let mut result = list_monitors_blocking()?;

    // Аппаратные device_path / szDevice, уже покрытые DDC/CI / WMI / SDR.
    let hardware_paths: HashSet<String> = result
        .iter()
        .filter_map(|m| m.id.0.split_once('|').map(|(_, d)| d.to_owned()))
        .collect();
    // DDC/CI-мониторы могут иметь id по описанию (когда DisplayConfig не ответил) —
    // собираем и их, чтобы не задублировать [SW]-оверлеем.
    let ddcci_descriptions: Vec<String> = result
        .iter()
        .filter(|m| m.id.0.starts_with("ddcci|"))
        .filter_map(|m| m.id.0.strip_prefix("ddcci|").map(str::to_string))
        .collect();

    let wmi_list = unsafe { wmi::enumerate_wmi_brightness() }.unwrap_or_default();
    let handles = unsafe { display::enumerate_monitor_handles() };
    // DisplayConfig-записи для EDID/friendly-имени [SW]-мониторов (матч по viewGdiDeviceName).
    let displays = unsafe { display::enumerate_displays() }.unwrap_or_default();

    let mut overlay_count = 0;
    for h in &handles {
        let (sz_device, rc) = match unsafe { display::monitor_info_ex(*h) } {
            Some(v) => v,
            None => {
                tracing::warn!("GetMonitorInfoW failed for an active monitor; skipping overlay");
                continue;
            }
        };
        tracing::info!(
            device = %sz_device,
            rect = format!("{}x{} @({}, {})", rc.right - rc.left, rc.bottom - rc.top, rc.left, rc.top),
            "monitor handle (overlay scan)"
        );

        // Покрыт DDC/CI по device_path?
        if hardware_paths.contains(&sz_device) {
            continue;
        }
        // Покрыт WMI?
        if wmi_covers(&sz_device, &wmi_list) {
            continue;
        }
        // Покрыт SDR white level? SDR-id использует DisplayConfig device_path
        // (`\\?\DISPLAY#...`), а не szDevice — матчим через gdi_device_name.
        if displays.iter().any(|d| {
            (d.gdi_device_name == sz_device || d.device_path == sz_device)
                && result
                    .iter()
                    .any(|m| m.id.0 == format!("sdr|{}", d.device_path))
        }) {
            continue;
        }
        // DDC/CI по описанию (DisplayConfig не ответил): сверяем с физическим описанием.
        let phys_desc = unsafe {
            ddc::PhysicalMonitors::acquire(*h)
                .map(|p| p.description())
                .unwrap_or_default()
        };
        if !phys_desc.is_empty() && ddcci_descriptions.iter().any(|d| d == &phys_desc) {
            continue;
        }

        let id = format!("overlay|{}", sz_device);
        // Реальное имя из DisplayConfig (EDID/friendly), матч по viewGdiDeviceName == szDevice.
        let friendly = displays
            .iter()
            .find(|d| {
                (!d.gdi_device_name.is_empty() && d.gdi_device_name == sz_device)
                    || (!d.device_path.is_empty() && d.device_path == sz_device)
            })
            .map(|d| d.friendly_name.clone())
            .unwrap_or_default();
        let name = if !friendly.is_empty() {
            friendly
        } else if !sz_device.is_empty() {
            pretty_device_name(&sz_device)
        } else {
            "Display".to_string()
        };
        result.push(MonitorInfo {
            id: MonitorId::new(id.clone()),
            name,
            connection: ConnectionType::Overlay,
            range: BrightnessRange { min: 0, max: 100 },
            current_brightness: cache.get(&id).copied().unwrap_or(100),
            supported_vcp_codes: vec![],
            needs_normalization: false,
            backend_kind: BackendKind::SoftwareOverlay,
        });
        overlay_count += 1;
    }

    tracing::info!(
        total = result.len(),
        overlays = overlay_count,
        handles = handles.len(),
        "list_monitors_with_overlay: final monitor list"
    );
    for m in &result {
        tracing::info!(
            name = %m.name,
            ?m.backend_kind,
            brightness = m.current_brightness,
            id = %m.id.0,
            "final monitor"
        );
    }

    if result.is_empty() {
        tracing::error!(
            "list_monitors returned EMPTY: no HMONITOR from EnumDisplayMonitors and no DDC/CI/WMI/SDR monitors"
        );
    }

    Ok(result)
}

/// Эвристика: WMI-панель покрывает данный дисплей (иначе — добавляем overlay).
/// InstanceName WMI обычно содержит идентификатор дисплея (например `DISPLAY1`).
fn wmi_covers(device_path: &str, wmi_list: &[wmi::WmiMonitor]) -> bool {
    let tail = device_path
        .rsplit('\\')
        .next()
        .unwrap_or(device_path)
        .to_uppercase();
    if tail.is_empty() {
        return false;
    }
    wmi_list
        .iter()
        .any(|w| w.instance_name.to_uppercase().contains(&tail))
}

/// Имя встроенной панели из WMI InstanceName (выцепляем сегмент с моделью).
fn wmi_display_name(instance_name: &str) -> String {
    instance_name
        .split('\\')
        .rev()
        .find(|s| !s.is_empty() && s.chars().any(|c| c.is_alphanumeric()))
        .unwrap_or(instance_name)
        .to_string()
}

/// Понятное имя дисплея из szDevice: `\\.\DISPLAY3` → `Display 3`.
/// Фолбэк — последний сегмент пути, иначе `Display`.
fn pretty_device_name(sz_device: &str) -> String {
    let tail = sz_device.rsplit('\\').next().unwrap_or(sz_device);
    if let Some(num) = tail.strip_prefix("DISPLAY") {
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            return format!("Display {num}");
        }
    }
    if !tail.is_empty() {
        return tail.to_string();
    }
    "Display".to_string()
}

fn get_brightness_blocking(id: &str) -> Result<u8, BackendError> {
    let (kind, value) = split_id(id).ok_or_else(|| not_found(id))?;
    match kind {
        "wmi" => {
            let monitors = unsafe { wmi::enumerate_wmi_brightness() }.map_err(backend_io)?;
            monitors
                .into_iter()
                .find(|m| m.instance_name == value)
                .map(|m| m.current_brightness)
                .ok_or_else(|| not_found(id))
        }
        "ddcci" => {
            let monitors = unsafe { ddc::enumerate() }.map_err(backend_io)?;
            let mon = monitors
                .into_iter()
                .find(|m| m.id == id)
                .ok_or_else(|| not_found(id))?;
            let max = mon.max.max(1);
            Ok(normalize(mon.current, max))
        }
        "sdr" => {
            let displays = unsafe { display::enumerate_displays() }.map_err(backend_io)?;
            let entry = displays
                .into_iter()
                .find(|d| d.device_path == value)
                .ok_or_else(|| not_found(id))?;
            let level = unsafe { display::get_sdr_white_level(&entry) }.map_err(backend_io)?;
            Ok(normalize(level, 1000))
        }
        _ => Err(not_found(id)),
    }
}

fn set_brightness_blocking(id: &str, value: u8) -> Result<(), BackendError> {
    let (kind, val) = split_id(id).ok_or_else(|| not_found(id))?;
    match kind {
        "wmi" => unsafe { wmi::set_wmi_brightness(val, value) }.map_err(backend_io),
        "ddcci" => {
            // val — szDevice (`\\.\DISPLAY1`) из id "ddcci|\\.\DISPLAY1". Прямой
            // вызов по HMONITOR вместо полного ddc::enumerate() на каждый шаг drag.
            unsafe { ddc::set_brightness_by_device(val, value) }.map_err(backend_io)
        }
        "sdr" => {
            let displays = unsafe { display::enumerate_displays() }.map_err(backend_io)?;
            let entry = displays
                .into_iter()
                .find(|d| d.device_path == val)
                .ok_or_else(|| not_found(id))?;
            let hw = denormalize(value, 1000);
            unsafe { display::set_sdr_white_level(&entry, hw) }
                .map_err(|e| BackendError::Transient(e.to_string()))
        }
        _ => Err(not_found(id)),
    }
}

fn get_vcp_blocking(id: &str, code: u8) -> Result<u8, BackendError> {
    let (kind, _) = split_id(id).ok_or_else(|| not_found(id))?;
    match kind {
        "ddcci" => {
            let monitors = unsafe { ddc::enumerate() }.map_err(backend_io)?;
            let mon = monitors
                .into_iter()
                .find(|m| m.id == id)
                .ok_or_else(|| not_found(id))?;
            let (current, _) = unsafe { ddc::get_vcp(mon.phys.first_handle(), code) }
                .map_err(|e| BackendError::Transient(e.to_string()))?;
            Ok(current as u8)
        }
        "wmi" => Err(BackendError::Unsupported(id.to_string())),
        _ => Err(not_found(id)),
    }
}

fn set_vcp_blocking(id: &str, code: u8, value: u8) -> Result<(), BackendError> {
    let (kind, _) = split_id(id).ok_or_else(|| not_found(id))?;
    match kind {
        "ddcci" => {
            let monitors = unsafe { ddc::enumerate() }.map_err(backend_io)?;
            let mon = monitors
                .into_iter()
                .find(|m| m.id == id)
                .ok_or_else(|| not_found(id))?;
            unsafe {
                let handle = mon.phys.first_handle();
                ddc::set_vcp(handle, code, value as u32)
                    .map_err(|e| BackendError::Transient(e.to_string()))?;
            }
            Ok(())
        }
        "wmi" => Err(BackendError::Unsupported(id.to_string())),
        _ => Err(not_found(id)),
    }
}

#[async_trait]
impl MonitorBackend for WindowsBackend {
    async fn list_monitors(&self) -> Result<Vec<MonitorInfo>, BackendError> {
        let cache = self.cached_brightness_map();
        task::spawn_blocking(move || list_monitors_with_overlay(cache))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    async fn get_brightness(&self, id: &MonitorId) -> Result<u8, BackendError> {
        let id = id.0.clone();
        if id.starts_with("overlay|") {
            // Программный оверлей: яркость из кэша (аппаратно не читается).
            return Ok(self.cached_brightness(&id).unwrap_or(100));
        }
        task::spawn_blocking(move || get_brightness_blocking(&id))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    async fn set_brightness(&self, id: &MonitorId, value: u8) -> Result<(), BackendError> {
        let id = id.0.clone();

        // Чисто программный оверлей-монитор.
        if id.starts_with("overlay|") {
            self.overlay
                .set_brightness(&MonitorId::new(id.clone()), value);
            self.cache_brightness(&id, value);
            return Ok(());
        }

        // Аппаратный монитор: device_path — часть id после первого '|'.
        let device = id
            .rsplit_once('|')
            .map(|(_, d)| d.to_owned())
            .unwrap_or_default();

        // Gamma ramp (опция per-monitor) — вместо оверлея, если включена.
        let gamma_on = {
            let guard = self.gamma_devices.lock().unwrap_or_else(|p| p.into_inner());
            guard.contains(&device) || guard.contains(&id)
        };
        if gamma_on {
            let gamma = self.gamma.clone();
            let dev = device.clone();
            let ok = task::spawn_blocking(move || gamma.set_brightness(&dev, value))
                .await
                .map_err(|e| BackendError::Io(e.to_string()))?;
            if ok {
                self.cache_brightness(&id, value);
                return Ok(());
            }
            tracing::warn!(device = %device, "gamma ramp rejected (HDR/heavy dim), falling back to overlay");
            self.overlay
                .set_brightness(&MonitorId::new(id.clone()), value);
            self.cache_brightness(&id, value);
            return Ok(());
        }

        // Аппаратный путь: DDC/CI / WMI / SDR white level.
        let id_for_task = id.clone();
        let res = task::spawn_blocking(move || set_brightness_blocking(&id_for_task, value))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?;
        res?;

        self.cache_brightness(&id, value);
        Ok(())
    }

    async fn get_vcp(&self, id: &MonitorId, code: u8) -> Result<u8, BackendError> {
        let id = id.0.clone();
        if id.starts_with("overlay|") {
            return Err(BackendError::Unsupported(id));
        }
        task::spawn_blocking(move || get_vcp_blocking(&id, code))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    async fn set_vcp(&self, id: &MonitorId, code: u8, value: u8) -> Result<(), BackendError> {
        let id = id.0.clone();
        if id.starts_with("overlay|") {
            return Err(BackendError::Unsupported(id));
        }
        task::spawn_blocking(move || set_vcp_blocking(&id, code, value))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    fn release(&self) {
        // Оверлеи уничтожаются дропом OverlayManager; LUT восстанавливается дропом GammaBackend.
    }

    fn reset_software(&self) {
        self.overlay.reset_all();
        self.gamma.restore_all();
        let mut map = self
            .software_brightness
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for v in map.values_mut() {
            *v = 100;
        }
    }
}

/// Полная диагностика мониторов для `lumarust.exe --diagnose`.
///
/// Обходит все слои обнаружения и возвращает человекочитаемый отчёт:
/// DisplayConfig-выводы (EDID/friendly/GDI-имена), HMONITOR-хендлы с DDC/CI
/// (число физических мониторов, VCP 0x10, dxva2-фолбэк), WMI-панели и итоговый
/// список бэкенда (включая [SW]-оверлеи). Вызывается синхронно из CLI-режима.
#[must_use]
pub fn diagnose_report() -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "LumaRust --diagnose");
    let _ = writeln!(out, "===================");

    // === 1. DisplayConfig: активные выводы + EDID/friendly/GDI-имена ===
    let displays = unsafe { display::enumerate_displays() }.unwrap_or_default();
    let _ = writeln!(out,);
    let _ = writeln!(out, "[DisplayConfig] {} active path(s)", displays.len());
    for d in &displays {
        let _ = writeln!(out, "  device_path       = {}", d.device_path);
        let _ = writeln!(out, "  friendly_name     = {}", d.friendly_name);
        let _ = writeln!(out, "  gdi_device_name   = {}", d.gdi_device_name);
        let _ = writeln!(out, "  edid_product_code = {:04X}", d.edid_product_code);
    }

    // === 2. HMONITOR + DDC/CI: физические мониторы, VCP 0x10, dxva2-фолбэк ===
    let handles = unsafe { display::enumerate_monitor_handles() };
    let _ = writeln!(out,);
    let _ = writeln!(
        out,
        "[HMONITOR / DDC/CI] {} monitor handle(s)",
        handles.len()
    );
    for h in &handles {
        let (sz_device, rc) = unsafe { display::monitor_info_ex(*h) }.unwrap_or_default();
        let _ = writeln!(
            out,
            "  szDevice = {} ({}x{} @({}, {}))",
            sz_device,
            rc.right - rc.left,
            rc.bottom - rc.top,
            rc.left,
            rc.top
        );
        match unsafe { ddc::PhysicalMonitors::acquire_with_retry(*h) } {
            Ok(phys) => {
                if phys.is_empty() {
                    let _ = writeln!(out, "    physical monitors: 0 (no DDC/CI)");
                } else {
                    let _ = writeln!(
                        out,
                        "    physical monitors: {} | desc = {}",
                        phys.len(),
                        phys.description()
                    );
                    let handle = phys.first_handle();
                    match unsafe { ddc::get_vcp(handle, ddc::BRIGHTNESS_VCP) } {
                        Ok((cur, max)) => {
                            let _ = writeln!(
                                out,
                                "    VCP 0x10 (brightness): current={} max={}",
                                cur, max
                            );
                        }
                        Err(e) => {
                            let _ = writeln!(out, "    VCP 0x10 failed: {}", e);
                            match unsafe { ddc::get_brightness_dxva2(*h) } {
                                Ok((min, cur, max)) => {
                                    let _ = writeln!(
                                        out,
                                        "    dxva2 GetMonitorBrightness fallback: min={} current={} max={}",
                                        min, cur, max
                                    );
                                }
                                Err(e2) => {
                                    let _ = writeln!(
                                        out,
                                        "    dxva2 GetMonitorBrightness fallback failed: {}",
                                        e2
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => {
                let _ = writeln!(out, "    GetPhysicalMonitorsFromHMONITOR failed: {}", e);
            }
        }
    }

    // === 3. WMI: встроенные панели ===
    let wmi = unsafe { wmi::enumerate_wmi_brightness() }.unwrap_or_default();
    let _ = writeln!(out,);
    let _ = writeln!(out, "[WMI] {} built-in panel(s)", wmi.len());
    for w in &wmi {
        let _ = writeln!(out, "  {} = {}%", w.instance_name, w.current_brightness);
    }

    // === 4. Итоговый список бэкенда (аппаратные + [SW]-оверлеи) ===
    let monitors = list_monitors_with_overlay(HashMap::new()).unwrap_or_default();
    let _ = writeln!(out,);
    let _ = writeln!(out, "[Backend list] {} monitor(s)", monitors.len());
    for m in &monitors {
        let _ = writeln!(
            out,
            "  {:<44} {:<16} {:>4}%  {}",
            m.id.0,
            format!("{:?}", m.backend_kind).to_lowercase(),
            m.current_brightness,
            m.name
        );
    }

    out
}
