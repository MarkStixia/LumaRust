//! Реальный Windows-backend: DDC/CI (dxva2), WMI `root\wmi`, HDR SDR white level.
//!
//! Весь Win32-код изолирован в подмодулях [`ddc`], [`display`], [`wmi`] и обёрнут
//! в `tokio::task::spawn_blocking`, чтобы не блокировать async-рантайм. Unsafe-участок
//! минимален и сосредоточен в тонких RAII-обёртках.

use async_trait::async_trait;
use tokio::task;

use crate::backend::{BackendError, MonitorBackend};
use crate::models::{BackendKind, BrightnessRange, ConnectionType, MonitorId, MonitorInfo};

mod ddc;
mod display;
mod gamma;
mod overlay;
mod wmi;

pub use gamma::GammaBackend;
pub use overlay::{OverlayCmd, OverlayManager};

/// Бэкенд поверх реальных Win32-вызовов (DDC/CI + WMI + SDR white level).
#[derive(Debug, Default)]
pub struct WindowsBackend;

impl WindowsBackend {
    pub fn new() -> Self {
        Self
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

/// Собрать список мониторов: DDC/CI + WMI, с дедупликацией встроенных панелей.
fn list_monitors_blocking() -> Result<Vec<MonitorInfo>, BackendError> {
    let ddcci = unsafe { ddc::enumerate() }.map_err(backend_io)?;
    // WMI может отсутствовать на десктопах без встроенной панели — не фатально.
    let wmi_list = unsafe { wmi::enumerate_wmi_brightness() }.unwrap_or_default();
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
        let name = if !mon.description.is_empty() {
            mon.description.clone()
        } else if !mon.friendly_name.is_empty() {
            mon.friendly_name.clone()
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
    for d in displays {
        if ddcci_paths.iter().any(|p| p == &d.device_path) {
            continue;
        }
        // get_sdr_white_level отвечает только на HDR-панелях; SDR-мониторы отсеиваются.
        let level = match unsafe { display::get_sdr_white_level(&d) } {
            Ok(l) => l,
            Err(_) => continue,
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

    Ok(result)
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
            let monitors = unsafe { ddc::enumerate() }.map_err(backend_io)?;
            let mon = monitors
                .into_iter()
                .find(|m| m.id == id)
                .ok_or_else(|| not_found(id))?;
            let max = mon.max.max(1);
            let hw = denormalize(value, max);
            unsafe {
                let handle = mon.phys.first_handle();
                ddc::set_vcp(handle, ddc::BRIGHTNESS_VCP, hw).map_err(|e| {
                    // Ошибки I²C/DDC обычно транзиентны (монитор занят, кабель).
                    BackendError::Transient(e.to_string())
                })?;
            }
            Ok(())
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
        task::spawn_blocking(list_monitors_blocking)
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    async fn get_brightness(&self, id: &MonitorId) -> Result<u8, BackendError> {
        let id = id.0.clone();
        task::spawn_blocking(move || get_brightness_blocking(&id))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    async fn set_brightness(&self, id: &MonitorId, value: u8) -> Result<(), BackendError> {
        let id = id.0.clone();
        task::spawn_blocking(move || set_brightness_blocking(&id, value))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    async fn get_vcp(&self, id: &MonitorId, code: u8) -> Result<u8, BackendError> {
        let id = id.0.clone();
        task::spawn_blocking(move || get_vcp_blocking(&id, code))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    async fn set_vcp(&self, id: &MonitorId, code: u8, value: u8) -> Result<(), BackendError> {
        let id = id.0.clone();
        task::spawn_blocking(move || set_vcp_blocking(&id, code, value))
            .await
            .map_err(|e| BackendError::Io(e.to_string()))?
    }

    fn release(&self) {
        // Все handle физических мониторов освобождены RAII-дропом PhysicalMonitors.
    }
}
