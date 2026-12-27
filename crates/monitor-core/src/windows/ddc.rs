//! DDC/CI (MCCS) через dxva2: физические мониторы и VCP-коды.
//!
//! Весь unsafe-код сосредоточен здесь: RAII-обёртка [`PhysicalMonitors`] гарантирует
//! `DestroyPhysicalMonitors` при дропе, а чтение/запись VCP — тонкие обёртки
//! над `GetVCPFeatureAndVCPFeatureReply` / `SetVCPFeature`.

use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply,
    SetVCPFeature, PHYSICAL_MONITOR,
};
use windows::Win32::Foundation::{GetLastError, HANDLE};
use windows::Win32::Graphics::Gdi::HMONITOR;

use super::{wide_to_string, win32_error};

/// VCP-код яркости (MCCS 0x10).
pub const BRIGHTNESS_VCP: u8 = 0x10;
/// VCP-код контраста (MCCS 0x12).
pub const CONTRAST_VCP: u8 = 0x12;

/// RAII-массив физических мониторов одного `HMONITOR`.
///
/// `Drop` вызывает `DestroyPhysicalMonitors`, поэтому дескрипторы не утекают.
pub struct PhysicalMonitors {
    inner: Vec<PHYSICAL_MONITOR>,
}

impl PhysicalMonitors {
    /// Получить физические мониторы для `hmonitor`.
    pub unsafe fn acquire(hmonitor: HMONITOR) -> windows::core::Result<Self> {
        // dxva2 заполняет массив до `dwPhysicalMonitorArraySize`; лишние слоты
        // остаются нулевыми (HANDLE(null)) и отсеиваются ниже.
        const MAX_PHYSICAL: usize = 16;
        let mut buf: Vec<PHYSICAL_MONITOR> = vec![PHYSICAL_MONITOR::default(); MAX_PHYSICAL];
        GetPhysicalMonitorsFromHMONITOR(hmonitor, &mut buf)?;
        buf.retain(|m| !m.hPhysicalMonitor.0.is_null());
        Ok(Self { inner: buf })
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Дескриптор первого физического монитора (основная панель).
    pub fn first_handle(&self) -> HANDLE {
        self.inner
            .first()
            .map(|m| m.hPhysicalMonitor)
            .unwrap_or(HANDLE(std::ptr::null_mut()))
    }

    /// Описание физического монитора из EDID (`szPhysicalMonitorDescription`).
    pub fn description(&self) -> String {
        self.inner
            .first()
            .map(|m| {
                // Копируем поле из packed-структуры (выравнивание [u16;128] может не совпадать).
                let desc = m.szPhysicalMonitorDescription;
                wide_to_string(&desc)
            })
            .unwrap_or_default()
    }
}

impl Drop for PhysicalMonitors {
    fn drop(&mut self) {
        if !self.inner.is_empty() {
            // SAFETY: массив получен из GetPhysicalMonitorsFromHMONITOR и ещё не уничтожен.
            unsafe {
                let _ = DestroyPhysicalMonitors(&self.inner);
            }
        }
    }
}

/// Монитор, доступный по DDC/CI, с закешированными текущим/макс. значением яркости.
pub struct DdcCiMonitor {
    pub id: String,
    pub phys: PhysicalMonitors,
    pub current: u32,
    pub max: u32,
    pub description: String,
    pub friendly_name: String,
    pub edid_product_code: Option<u16>,
}

/// Перечислить все DDC/CI-мониторы системы.
///
/// Для каждого `HMONITOR` obtains физические мониторы и пробует прочитать VCP 0x10;
/// мониторы без ответа DDC/CI (например внутренняя панель eDP) пропускаются.
pub unsafe fn enumerate() -> windows::core::Result<Vec<DdcCiMonitor>> {
    // DisplayConfig может не ответить — не фатально, id тогда строится по описанию.
    let displays = super::display::enumerate_displays().unwrap_or_default();
    let handles = super::display::enumerate_monitor_handles();
    let mut out = Vec::new();
    for hmonitor in handles {
        let phys = match PhysicalMonitors::acquire(hmonitor) {
            Ok(p) => p,
            Err(_) => continue,
        };
        if phys.is_empty() {
            continue;
        }
        let handle = phys.first_handle();
        let (current, max) = match get_vcp(handle, BRIGHTNESS_VCP) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let description = phys.description();
        let entry = displays
            .iter()
            .find(|d| friendly_match(&d.friendly_name, &description));
        let id = match entry {
            Some(d) => format!("ddcci|{}", d.device_path),
            None => format!("ddcci|{}", description),
        };
        out.push(DdcCiMonitor {
            id,
            phys,
            current,
            max,
            description: description.clone(),
            friendly_name: entry.map(|d| d.friendly_name.clone()).unwrap_or_default(),
            edid_product_code: entry.map(|d| d.edid_product_code),
        });
    }
    Ok(out)
}

/// Прочитать значение VCP-кода (текущее + максимум).
pub unsafe fn get_vcp(handle: HANDLE, code: u8) -> windows::core::Result<(u32, u32)> {
    let mut current: u32 = 0;
    let mut max: u32 = 0;
    let ok = GetVCPFeatureAndVCPFeatureReply(handle, code, None, &mut current, Some(&mut max));
    if ok == 0 {
        return Err(win32_error(GetLastError().0 as i32));
    }
    Ok((current, max))
}

/// Записать значение VCP-кода.
pub unsafe fn set_vcp(handle: HANDLE, code: u8, value: u32) -> windows::core::Result<()> {
    let ok = SetVCPFeature(handle, code, value);
    if ok == 0 {
        return Err(win32_error(GetLastError().0 as i32));
    }
    Ok(())
}

/// Нечёткое сопоставление friendly-name (DisplayConfig) и описания физического монитора (DDC/CI).
fn friendly_match(a: &str, b: &str) -> bool {
    let na = normalize(a);
    let nb = normalize(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    na == nb || na.contains(&nb) || nb.contains(&na)
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_uppercase()
}
