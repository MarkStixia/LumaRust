//! Gamma-затемнение через `SetDeviceGammaRamp` (SDR only).
//!
//! Альтернатива overlay-затемнению: меняет LUT (gamma ramp) видеоадаптера
//! конкретного монитора. Работает только на SDR (на HDR / сильном затемнении
//! `SetDeviceGammaRamp` может вернуть FALSE — тогда гарантированный откат к
//! исходной LUT и переход на `OverlayBackend`).
//!
//! `HDC` каждого монитора создаётся через `CreateDCW("DISPLAY", "\\.\DISPLAY1", ...)`
//! (имя устройства из `MONITORINFOEXW::szDevice`) и обёрнуто в RAII с `DeleteDC`.
//! Исходная LUT сохраняется при инициализации и восстанавливается на каждом пути
//! выхода (`Drop`, а также через `restore_all()` по WM_ENDSESSION / Ctrl+C / panic hook).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

use windows::core::BSTR;
use windows::Win32::Graphics::Gdi::{CreateDCW, DeleteDC, GetMonitorInfoW, HDC, MONITORINFOEXW};
use windows::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};

/// GAMMARANGE: 3 * 256 значений u16 (red, green, blue), каждое 0..=65535.
type GammaRamp = [u16; 768];

/// RAII-обёртка HDC: `DeleteDC` при Drop.
struct GdiHdc(HDC);

// SAFETY: GDI HDC (device context) не thread-affine (в отличие от HWND) и может
// использоваться с другого потока; создаётся на spawn_blocking-потоке, читается под Mutex.
unsafe impl Send for GdiHdc {}
// SAFETY: см. Send — состояние gamma защищено Mutex.
unsafe impl Sync for GdiHdc {}

impl Drop for GdiHdc {
    fn drop(&mut self) {
        // SAFETY: DeleteDC освобождает device context.
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

/// Состояние gamma одного монитора: DC + исходная LUT.
struct GammaState {
    hdc: GdiHdc,
    original: GammaRamp,
}

/// Менеджер gamma-затемнения по всем мониторам.
pub struct GammaBackend {
    states: Mutex<HashMap<String, GammaState>>,
}

impl GammaBackend {
    /// Создать DC и сохранить исходную LUT для каждого монитора.
    pub fn new() -> Self {
        let states = Mutex::new(HashMap::new());
        // SAFETY: enumerate_monitor_handles + CreateDCW/GetDeviceGammaRamp.
        unsafe {
            let handles = super::display::enumerate_monitor_handles();
            for hmonitor in handles {
                let mut mi = MONITORINFOEXW::default();
                mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
                // BOOL: 0 = сбой.
                if GetMonitorInfoW(hmonitor, std::ptr::addr_of_mut!(mi.monitorInfo).cast()).0 == 0 {
                    continue;
                }
                let device = super::wide_to_string(&mi.szDevice);
                if let Some(state) = create_gamma_state(&device) {
                    states
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert(device, state);
                }
            }
        }
        Self { states }
    }

    /// Есть ли gamma-состояние (DC + сохранённая LUT) для данного устройства.
    pub fn is_configured(&self, device: &str) -> bool {
        self.states
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(device)
    }

    /// Установить яркость через gamma ramp. Возвращает false при отказе
    /// (HDR / сильное затемнение) — вызывающий код должен откатиться к overlay.
    pub fn set_brightness(&self, device: &str, brightness: u8) -> bool {
        let ramp = ramp_for_brightness(brightness);
        let states = self
            .states
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(state) = states.get(device) {
            // SAFETY: SetDeviceGammaRamp на HDC этого монитора; ramp — 768 u16.
            unsafe {
                return SetDeviceGammaRamp(state.hdc.0, ramp.as_ptr() as *const c_void).0 != 0;
            }
        }
        false
    }

    /// Восстановить исходную LUT одного монитора.
    pub fn restore(&self, device: &str) {
        let states = self
            .states
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(state) = states.get(device) {
            // SAFETY: восстановление исходной LUT.
            unsafe {
                let _ = SetDeviceGammaRamp(state.hdc.0, state.original.as_ptr() as *const c_void);
            }
        }
    }

    /// Восстановить исходную LUT всех мониторов (пути выхода: WM_ENDSESSION, Ctrl+C, panic).
    pub fn restore_all(&self) {
        let states = self
            .states
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for state in states.values() {
            // SAFETY: восстановление исходной LUT.
            unsafe {
                let _ = SetDeviceGammaRamp(state.hdc.0, state.original.as_ptr() as *const c_void);
            }
        }
    }
}

impl Default for GammaBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for GammaBackend {
    fn drop(&mut self) {
        // Garантия: при нормальном завершении LUT всех мониторов восстановлена.
        self.restore_all();
    }
}

/// Создать DC монитора и сохранить его исходную LUT.
unsafe fn create_gamma_state(device: &str) -> Option<GammaState> {
    let driver = BSTR::from("DISPLAY");
    let dev = BSTR::from(device);
    // SAFETY: CreateDCW("DISPLAY", device, NULL, NULL) -> HDC монитора.
    let hdc = CreateDCW(&driver, &dev, windows::core::PCWSTR::null(), None);
    if hdc.0.is_null() {
        return None;
    }
    let mut original = [0u16; 768];
    // SAFETY: GetDeviceGammaRamp заполняет ramp (768 u16).
    let _ = GetDeviceGammaRamp(hdc, original.as_mut_ptr() as *mut c_void);
    Some(GammaState {
        hdc: GdiHdc(hdc),
        original,
    })
}

/// Gamma ramp для данной яркости: линейное масштабирование 0..65535.
/// brightness 100% -> исходный полный ramp (i*257), 0% -> всё в 0 (чёрный).
fn ramp_for_brightness(brightness: u8) -> GammaRamp {
    let mut ramp = [0u16; 768];
    let b = u32::from(brightness);
    for i in 0..256usize {
        let v = (i as u32 * 257 * b / 100) as u16;
        ramp[i] = v; // red
        ramp[256 + i] = v; // green
        ramp[512 + i] = v; // blue
    }
    ramp
}
