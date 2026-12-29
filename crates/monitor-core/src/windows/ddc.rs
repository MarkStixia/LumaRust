//! DDC/CI (MCCS) через dxva2: физические мониторы и VCP-коды.
//!
//! Весь unsafe-код сосредоточен здесь: RAII-обёртка [`PhysicalMonitors`] гарантирует
//! `DestroyPhysicalMonitors` при дропе, а чтение/запись VCP — тонкие обёртки
//! над `GetVCPFeatureAndVCPFeatureReply` / `SetVCPFeature`.

use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, SetMonitorBrightness,
    SetVCPFeature, PHYSICAL_MONITOR,
};
use windows::Win32::Foundation::{GetLastError, HANDLE};
use windows::Win32::Graphics::Gdi::HMONITOR;

use super::{wide_to_string, win32_error};

/// VCP-код яркости (MCCS 0x10).
pub const BRIGHTNESS_VCP: u8 = 0x10;
/// VCP-код контраста (MCCS 0x12).
pub const CONTRAST_VCP: u8 = 0x12;

/// Максимум физических мониторов в буфере (ограничение Before allocation).
const MAX_PHYSICAL: usize = 16;
/// Число попыток DDC/CI-вызова с паузой 50 мс (транзиентные I²C-ошибки).
const DDC_RETRIES: u32 = 5;
/// Пауза между ретраями DDC/CI-зонда (мс): даёт плавающему I2C-линку
/// восстановиться между попытками (монитор с медленным MCCS-контроллером).
const DDC_RETRY_DELAY_MS: u64 = 100;

/// RAII-массив физических мониторов одного `HMONITOR`.
///
/// `Drop` вызывает `DestroyPhysicalMonitors`, поэтому дескрипторы не утекают.
pub struct PhysicalMonitors {
    inner: Vec<PHYSICAL_MONITOR>,
}

impl PhysicalMonitors {
    /// Получить физические мониторы для `hmonitor`.
    ///
    /// Сначала узнаём точное число мониторов через
    /// `GetNumberOfPhysicalMonitorsFromHMONITOR` и выделяем буфер под него
    /// (с клампом `MAX_PHYSICAL`), затем заполняем через
    /// `GetPhysicalMonitorsFromHMONITOR`.
    pub unsafe fn acquire(hmonitor: HMONITOR) -> windows::core::Result<Self> {
        let mut count: u32 = 0;
        GetNumberOfPhysicalMonitorsFromHMONITOR(hmonitor, &mut count)?;
        if count == 0 {
            return Ok(Self { inner: Vec::new() });
        }
        let count = (count as usize).min(MAX_PHYSICAL);
        let mut buf: Vec<PHYSICAL_MONITOR> = vec![PHYSICAL_MONITOR::default(); count];
        GetPhysicalMonitorsFromHMONITOR(hmonitor, &mut buf)?;
        buf.retain(|m| !m.hPhysicalMonitor.0.is_null());
        Ok(Self { inner: buf })
    }

    /// `acquire` с ретраями: DDC/CI-ответы часто транзиентны (монитор занят,
    /// кабель, плавающий I2C). Пустой список — когда
    /// `GetNumberOfPhysicalMonitorsFromHMONITOR` временно возвращает 0, потому
    /// что DDC/CI-линк ещё не поднялся — тоже транзиентное состояние и
    /// ретраится. Без этого один неудачный момент зонда роняет монитор, который
    /// напрямую поддерживает DDC/CI (напр. AQ32H3), намертво в `[SW]`-оверлей.
    pub unsafe fn acquire_with_retry(hmonitor: HMONITOR) -> windows::core::Result<Self> {
        let mut last_err = None;
        for attempt in 0..DDC_RETRIES {
            match Self::acquire(hmonitor) {
                Ok(p) if !p.is_empty() => return Ok(p),
                Ok(_) => {
                    // Пустой список: DDC/CI-линк временно молчит — ретраим с паузой.
                    if attempt + 1 < DDC_RETRIES {
                        std::thread::sleep(std::time::Duration::from_millis(DDC_RETRY_DELAY_MS));
                    }
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt + 1 < DDC_RETRIES {
                        std::thread::sleep(std::time::Duration::from_millis(DDC_RETRY_DELAY_MS));
                    }
                }
            }
        }
        match last_err {
            Some(e) => Err(e),
            // Все попытки дали пустой список — отдаём пустой (не Err), чтобы
            // enumerate корректно ушёл в [SW]-фолбэк.
            None => Ok(Self { inner: Vec::new() }),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Число физических мониторов в буфере (для диагностики `--diagnose`).
    pub fn len(&self) -> usize {
        self.inner.len()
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
/// Для каждого `HMONITOR` obtains физические мониторы и пробует прочитать VCP 0x10
/// (с ретраями); мониторы без ответа DDC/CI (внутренняя панель eDP, DP-монитор без
/// MCCS) пропускаются — их позже покроет `[SW]`-фолбэк в `list_monitors_with_overlay`.
pub unsafe fn enumerate() -> windows::core::Result<Vec<DdcCiMonitor>> {
    // DisplayConfig может не ответить — не фатально, id тогда строится по sz_device/описанию.
    let displays = super::display::enumerate_displays().unwrap_or_default();
    let handles = super::display::enumerate_monitor_handles();
    let mut out = Vec::new();
    for hmonitor in handles {
        // szDevice (`\\.\DISPLAY1`) — стабильный ключ из EnumDisplayMonitors, даже
        // когда QueryDisplayConfig не ответил.
        let sz_device = super::display::monitor_info_ex(hmonitor)
            .map(|(name, _)| name)
            .unwrap_or_default();
        let phys = match PhysicalMonitors::acquire_with_retry(hmonitor) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(
                    device = %sz_device,
                    error = %e,
                    "GetPhysicalMonitorsFromHMONITOR failed (no DDC/CI)"
                );
                continue;
            }
        };
        if phys.is_empty() {
            tracing::warn!(device = %sz_device, "GetPhysicalMonitorsFromHMONITOR returned no monitors");
            continue;
        }
        let handle = phys.first_handle();
        let (current, max) = match get_vcp_with_retry(handle, BRIGHTNESS_VCP) {
            Ok(v) => v,
            Err(e) => {
                // Фолбэк: dxva2 high-level GetMonitorBrightness (работает без сырого VCP 0x10).
                match get_brightness_dxva2(hmonitor) {
                    Ok((_min, cur, max)) => {
                        tracing::info!(
                            device = %sz_device,
                            current = cur,
                            max,
                            "dxva2 GetMonitorBrightness fallback (VCP 0x10 silent)"
                        );
                        (cur, max)
                    }
                    Err(e2) => {
                        tracing::warn!(
                            device = %sz_device,
                            error = %e,
                            fallback_error = %e2,
                            last_error = GetLastError().0,
                            "no DDC/CI brightness: VCP 0x10 and dxva2 GetMonitorBrightness both failed"
                        );
                        continue;
                    }
                }
            }
        };
        let description = phys.description();
        // Матчинг DisplayConfig-записи по szDevice (`\\.\DISPLAY1`): надёжнее
        // нечёткого сравнения строк description/friendly_name. gdi_device_name
        // (viewGdiDeviceName) и device_path совпадают с MONITORINFOEXW.szDevice.
        let entry = displays
            .iter()
            .find(|d| {
                (!d.gdi_device_name.is_empty() && d.gdi_device_name == sz_device)
                    || (!d.device_path.is_empty() && d.device_path == sz_device)
            })
            .or_else(|| {
                displays
                    .iter()
                    .find(|d| friendly_match(&d.friendly_name, &description))
            });
        // id по sz_device (стабильно), иначе по описанию физического монитора.
        let id = if !sz_device.is_empty() {
            format!("ddcci|{}", sz_device)
        } else {
            format!("ddcci|{}", description)
        };
        tracing::info!(
            device = %sz_device,
            description = %description,
            current,
            max,
            "DDC/CI monitor detected"
        );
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

/// Установить яркость DDC/CI-монитора по szDevice (`\\.\DISPLAY1`) без полного
/// `enumerate()`: находим HMONITOR по szDevice, читаем max VCP 0x10 и пишем значение.
///
/// Вызывается на каждом шаге drag — полный `enumerate()` с ретраями по всем
/// HMONITOR здесь слишком дорог (descriptive + VCP-чтение каждого монитора).
pub unsafe fn set_brightness_by_device(
    sz_device: &str,
    value_pct: u8,
) -> windows::core::Result<()> {
    let handles = super::display::enumerate_monitor_handles();
    let hmonitor = handles
        .into_iter()
        .find(|h| {
            super::display::monitor_info_ex(*h)
                .map(|(name, _)| name == sz_device)
                .unwrap_or(false)
        })
        .ok_or_else(|| win32_error(31))?;
    let phys = PhysicalMonitors::acquire_with_retry(hmonitor)?;
    if phys.is_empty() {
        return Err(win32_error(31));
    }
    let handle = phys.first_handle();
    // Читаем max, чтобы денормализовать 0..=100 в аппаратные единицы; если сырой
    // VCP 0x10 молчит — берём max из dxva2 GetMonitorBrightness.
    let max = match get_vcp_with_retry(handle, BRIGHTNESS_VCP) {
        Ok((_cur, max)) => max,
        Err(_) => get_brightness_dxva2(hmonitor).map(|(_min, _cur, max)| max)?,
    };
    let max = max.max(1);
    let hw = (u32::from(value_pct) * max) / 100;
    match set_vcp(handle, BRIGHTNESS_VCP, hw) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Фолбэк: dxva2 high-level SetMonitorBrightness (работает без сырого VCP).
            tracing::warn!(
                device = %sz_device,
                error = %e,
                "SetVCPFeature(0x10) failed; trying dxva2 SetMonitorBrightness"
            );
            set_brightness_dxva2(handle, hw)
        }
    }
}

/// `get_vcp` с ретраями: пять попыток с паузой (DDC/CI often транзиентен,
/// а I2C-линк монитора с медленным MCCS может восстанавливаться не сразу).
unsafe fn get_vcp_with_retry(handle: HANDLE, code: u8) -> windows::core::Result<(u32, u32)> {
    let mut last = None;
    for attempt in 0..DDC_RETRIES {
        match get_vcp(handle, code) {
            Ok(v) => return Ok(v),
            Err(e) => {
                last = Some(e);
                if attempt + 1 < DDC_RETRIES {
                    std::thread::sleep(std::time::Duration::from_millis(DDC_RETRY_DELAY_MS));
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| win32_error(31)))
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

/// Фолбэк dxva2 high-level API: яркость через `GetMonitorBrightness`.
/// Работает даже когда сырой VCP 0x10 не отвечает (часть мониторов/кабелей).
/// Возвращает (min, current, max) в аппаратных единицах.
pub unsafe fn get_brightness_dxva2(hmonitor: HMONITOR) -> windows::core::Result<(u32, u32, u32)> {
    let mut min = 0u32;
    let mut cur = 0u32;
    let mut max = 0u32;
    let ok = GetMonitorBrightness(HANDLE(hmonitor.0), &mut min, &mut cur, &mut max);
    if ok == 0 {
        return Err(win32_error(GetLastError().0 as i32));
    }
    Ok((min, cur, max))
}

/// Фолбэк dxva2 high-level API: запись яркости через `SetMonitorBrightness`.
pub unsafe fn set_brightness_dxva2(handle: HANDLE, value: u32) -> windows::core::Result<()> {
    let ok = SetMonitorBrightness(handle, value);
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
