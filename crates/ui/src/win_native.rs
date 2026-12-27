//! Win32-обвязка Slint-окон LumaRust: DWM mica/acrylic + скругления,
//! toolwindow-стайль flyout'а, позиционирование у таскбара, автоскрытие при
//! потере фокуса и autostart через `HKCU\...\Run`.
//!
//! Весь unsafe-код сосредоточен здесь; функции вызываются из Slint event loop
//! (тот же поток, что создаёт окна winit), поэтому thread-local subclass-контекст
//! безопасен.

use std::sync::Arc;

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMSBT_MAINWINDOW, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, EnumWindows, GetCursorPos, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, SetWindowLongPtrW,
    SetWindowPos, GWLP_WNDPROC, GWL_EXSTYLE, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    WM_ACTIVATEAPP, WM_KILLFOCUS, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

/// Ключ autostart в реестре (HKCU\Software\Microsoft\Windows\CurrentVersion\Run).
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// Имя значения autostart.
const RUN_VALUE: &str = "LumaRust";

/// Subclass-контекст flyout'а: оригинальный wndproc + колбэк автоскрытия.
struct SubclassCtx {
    orig: isize,
    on_hide: Arc<dyn Fn() + Send + Sync>,
}

thread_local! {
    static SUBCLASS: std::cell::RefCell<Option<SubclassCtx>> = const { std::cell::RefCell::new(None) };
}

/// Контекст поиска окна по заголовку (для EnumWindows-callback, который не может
/// захватывать переменные — fn-указатель).
struct FindCtx {
    pid: u32,
    title: String,
    found: HWND,
}

thread_local! {
    static FIND: std::cell::RefCell<Option<FindCtx>> = const { std::cell::RefCell::new(None) };
}

/// Найти HWND окна Slint по заголовку (окна этого же процесса).
pub fn find_hwnd_by_title(title: &str) -> Option<HWND> {
    unsafe {
        let pid = GetCurrentProcessId();
        FIND.with(|f| {
            *f.borrow_mut() = Some(FindCtx {
                pid,
                title: title.to_owned(),
                found: HWND::default(),
            })
        });
        let _ = EnumWindows(Some(enum_window_cb), LPARAM(0));
        let found = FIND
            .with(|f| f.borrow().as_ref().map(|c| c.found))
            .unwrap_or_default();
        if found.0.is_null() {
            None
        } else {
            Some(found)
        }
    }
}

unsafe extern "system" fn enum_window_cb(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    let (pid, title) = FIND.with(|f| {
        let c = f.borrow();
        let c = c.as_ref().expect("FIND context set before EnumWindows");
        (c.pid, c.title.clone())
    });
    let mut proc_pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut proc_pid));
    if proc_pid != pid {
        return BOOL::from(true);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL::from(true);
    }
    let mut buf = vec![0u16; len as usize + 1];
    let copied = GetWindowTextW(hwnd, &mut buf);
    if copied > 0 {
        let text = String::from_utf16_lossy(&buf[..copied as usize]);
        if text == title {
            FIND.with(|f| {
                f.borrow_mut().as_mut().expect("FIND context set").found = hwnd;
            });
            return BOOL::from(false);
        }
    }
    BOOL::from(true)
}

/// Применить DWM-атрибут окна; true при успехе (Win10 может отклонять backdrop).
fn dwm_set(
    hwnd: HWND,
    attr: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE,
    value: u32,
) -> bool {
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attr,
            &value as *const u32 as *const std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
    }
}

/// Flyout: скругления + transient backdrop (Mica/Acrylic поверх других окон).
/// Возвращает false, если backdrop не поддерживается (Win10) — UI переключится
/// на непрозрачный фон из Palette.
pub fn apply_flyout_backdrop(hwnd: HWND) -> bool {
    let corner = dwm_set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
    let backdrop = dwm_set(
        hwnd,
        DWMWA_SYSTEMBACKDROP_TYPE,
        DWMSBT_TRANSIENTWINDOW.0 as u32,
    );
    corner && backdrop
}

/// Settings: скругления + immersive dark mode + mainwindow backdrop (Mica).
pub fn apply_settings_backdrop(hwnd: HWND, dark: bool) -> bool {
    let corner = dwm_set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
    let dark_ok = dwm_set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
    let backdrop = dwm_set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW.0 as u32);
    corner && dark_ok && backdrop
}

/// Обновить immersive dark mode при смене темы (окно уже создано).
pub fn set_dark_mode(hwnd: HWND, dark: bool) {
    let _ = dwm_set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
}

/// Flyout: toolwindow (не в Alt+Tab, не в таскбаре) + topmost.
pub fn make_flyout_toolwindow_topmost(hwnd: HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new_ex = (ex as u32 | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Позиция flyout'а у таскбара (правый нижний угол work area монитора под
/// курсором, отступ 12px). Возвращает логические координаты для Slint
/// `set_position` (физические пиксели делятся на scale factor).
///
/// `flyout_w`/`flyout_h` — размер окна в логических пикселях.
pub fn flyout_position_near_taskbar(
    scale: f32,
    flyout_w: i32,
    flyout_h: i32,
) -> Option<(i32, i32)> {
    unsafe {
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let hmon = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(hmon, &mut mi);
        let work = mi.rcWork;
        let margin = 12;
        let x = work.right - margin - flyout_w;
        let y = work.bottom - margin - flyout_h;
        let scale = scale.max(0.01);
        Some(((x as f32 / scale) as i32, (y as f32 / scale) as i32))
    }
}

/// Subclass'нуть wndproc flyout'а: при потере фокуса (клик в другое окно,
/// Alt+Tab) — вызвать `on_hide` (скрыть, не выходя из приложения).
pub fn subclass_hide_on_focus_loss(hwnd: HWND, on_hide: Arc<dyn Fn() + Send + Sync>) {
    unsafe {
        let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = flyout_wndproc;
        SUBCLASS.with(|s| {
            *s.borrow_mut() = Some(SubclassCtx {
                orig: SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc as isize),
                on_hide,
            });
        });
    }
}

unsafe extern "system" fn flyout_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            SUBCLASS.with(|s| {
                if let Some(c) = s.borrow().as_ref() {
                    (c.on_hide)();
                }
            });
        }
        WM_ACTIVATEAPP => {
            // wparam == 0 — приложение деактивировано (Alt+Tab и т.п.).
            if wparam.0 == 0 {
                SUBCLASS.with(|s| {
                    if let Some(c) = s.borrow().as_ref() {
                        (c.on_hide)();
                    }
                });
            }
        }
        _ => {}
    }
    SUBCLASS.with(|s| {
        if let Some(c) = s.borrow().as_ref() {
            let orig: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT> =
                Some(std::mem::transmute::<
                    isize,
                    unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                >(c.orig));
            CallWindowProcW(orig, hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    })
}

/// Autostart: запись/удаление значения в `HKCU\...\Run` (путь к текущему exe).
pub fn set_autostart(enabled: bool) -> anyhow::Result<()> {
    unsafe {
        let run_key_wide: Vec<u16> = RUN_KEY.encode_utf16().chain(std::iter::once(0)).collect();
        let run_value_wide: Vec<u16> = RUN_VALUE.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey = HKEY::default();
        let err = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(run_key_wide.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        );
        if err.0 != 0 {
            anyhow::bail!("RegCreateKeyExW failed (win32 err {})", err.0);
        }
        if enabled {
            let exe = std::env::current_exe()?;
            let cmd = format!("\"{}\"", exe.display());
            let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
            let err = RegSetValueExW(
                hkey,
                PCWSTR(run_value_wide.as_ptr()),
                None,
                REG_SZ,
                Some(&bytes),
            );
            if err.0 != 0 {
                anyhow::bail!("RegSetValueExW failed (win32 err {})", err.0);
            }
        } else {
            let err = RegDeleteValueW(hkey, PCWSTR(run_value_wide.as_ptr()));
            if err.0 != 0 && err.0 != 2 {
                // 2 = ERROR_FILE_NOT_FOUND: значения и не было.
                anyhow::bail!("RegDeleteValueW failed (win32 err {})", err.0);
            }
        }
        let err = RegCloseKey(hkey);
        if err.0 != 0 {
            anyhow::bail!("RegCloseKey failed (win32 err {})", err.0);
        }
    }
    Ok(())
}
