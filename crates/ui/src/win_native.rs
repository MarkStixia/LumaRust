//! Win32-обвязка Slint-окон LumaRust: DWM mica/acrylic + скругления,
//! toolwindow-стайль flyout'а, позиционирование у таскбара, автоскрытие при
//! потере фокуса и autostart через `HKCU\...\Run`.
//!
//! Весь unsafe-код сосредоточен здесь; функции вызываются из Slint event loop
//! (тот же поток, что создаёт окна winit), поэтому thread-local subclass-контекст
//! безопасен.

use std::sync::Arc;

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Memory::{
    SetProcessWorkingSetSizeEx, SETPROCESSWORKINGSETSIZEEX_FLAGS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_BINARY, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT, ReleaseCapture,
    SetCapture,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, EnumWindows, GetCursorPos, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_WNDPROC, GWL_EXSTYLE, HWND_TOP, HWND_TOPMOST, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW, WM_ACTIVATEAPP, WM_DISPLAYCHANGE, WM_KILLFOCUS,
    WM_LBUTTONUP, WM_RBUTTONUP, WM_POWERBROADCAST, WM_WINDOWPOSCHANGED, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

/// Ключ autostart в реестре (HKCU\Software\Microsoft\Windows\CurrentVersion\Run).
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// Имя значения autostart.
const RUN_VALUE: &str = "LumaRust";

/// Subclass-контекст flyout'а: оригинальный wndproc + колбэк автоскрытия
/// + момент последнего ПОКАЗА (cooldown против мгновенного скрытия при открытии).
struct SubclassCtx {
    orig: isize,
    on_hide: Arc<dyn Fn() + Send + Sync>,
    /// Колбэк на WM_POWERBROADCAST (resume) / WM_DISPLAYCHANGE: отложенный rescan
    /// мониторов (устройство могло сменить режим/разрешение при выходе из сна).
    on_power_rescan: Arc<dyn Fn() + Send + Sync>,
    /// Метка времени последнего показа flyout (мс от Unix-epoch). Cooldown 350 мс
    /// считает от показа: не скрывать flyout сразу после открытия (фокус-перехваты).
    last_show_ms: std::cell::Cell<u128>,
}

/// Cooldown автоскрытия по потере фокуса: не скрывать flyout сразу после показа
/// (иначе показ/скрытие дёргаются при фокус-перехватах).
const FOCUS_LOSS_COOLDOWN_MS: u128 = 350;

thread_local! {
    static SUBCLASS: std::cell::RefCell<Option<SubclassCtx>> = const { std::cell::RefCell::new(None) };
}

// Отдельный subclass-контекст окна меню трея (не конфликтует с flyout).
thread_local! {
    static MENU_SUBCLASS: std::cell::RefCell<Option<SubclassCtx>> = const { std::cell::RefCell::new(None) };
}

// Subclass окна Settings: принудительно держим toolwindow exstyle + sun-иконку
// (winit асинхронно сбрасывает их на WM_SETICON/EXSTYLE после show/focus).
thread_local! {
    static SETTINGS_SUBCLASS: std::cell::RefCell<Option<SubclassCtx>> = const { std::cell::RefCell::new(None) };
}

/// Кеш sun-иконки (HICON как isize): create_app_icon аллоцирует DIB+CreateIconIndirect,
/// дёргать его на каждом WM_WINDOWPOSCHANGED дорого — создаём один раз.
fn cached_sun_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    use windows::Win32::UI::WindowsAndMessaging::HICON;
    static CACHE: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    let v = *CACHE.get_or_init(|| unsafe { monitor_core::windows::tray::create_app_icon() }.0 as isize);
    HICON(v as *mut core::ffi::c_void)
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

thread_local! {
    static ANY_FIND: std::cell::RefCell<Option<(Vec<String>, HWND)>> =
        const { std::cell::RefCell::new(None) };
}

/// Найти HWND окна этого процесса, заголовок которого содержит одну из подстрок
/// `needles` (язык-независимо: передаём и RU-, и EN-вариант). Заголовки Slint-окон
/// меняются вместе с L10n.ru, поэтому точное сравнение не подходит.
pub fn find_hwnd_by_title_any(needles: &[&str]) -> Option<HWND> {
    unsafe {
        ANY_FIND.with(|f| {
            *f.borrow_mut() = Some((
                needles.iter().map(|s| s.to_string()).collect(),
                HWND::default(),
            ))
        });
        let _ = EnumWindows(Some(any_enum_window_cb), LPARAM(0));
        let found = ANY_FIND
            .with(|f| f.borrow().as_ref().map(|c| c.1))
            .unwrap_or_default();
        if found.0.is_null() {
            None
        } else {
            Some(found)
        }
    }
}

unsafe extern "system" fn any_enum_window_cb(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    let needles = ANY_FIND.with(|f| {
        let c = f.borrow();
        let c = c.as_ref().expect("ANY_FIND context set before EnumWindows");
        c.0.clone()
    });
    let mut proc_pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut proc_pid));
    if proc_pid != GetCurrentProcessId() {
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
        if needles.iter().any(|n| text.contains(n.as_str())) {
            ANY_FIND.with(|f| {
                f.borrow_mut().as_mut().expect("ANY_FIND context set").1 = hwnd;
            });
            return BOOL::from(false);
        }
    }
    BOOL::from(true)
}

/// HWND окна Settings: «Настройки» (RU) / «Settings» (EN).
pub fn find_settings_hwnd() -> Option<HWND> {
    find_hwnd_by_title_any(&["Настройки", "Settings"])
}

/// HWND окна контекстного меню трея: «Меню» (RU) / «Menu» (EN).
pub fn find_menu_hwnd() -> Option<HWND> {
    find_hwnd_by_title_any(&["Меню", "Menu"])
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

/// Flyout (Win11): скругления углов рисует сам DWM (DWMWCP_ROUND), плюс
/// immersive dark mode и тонкая рамка по контуру. БЕЗ DWMWA_SYSTEMBACKDROP_TYPE:
/// renderer-software рисует в сплошной непрозрачный HWND, backdrop не нужен и
/// раньше оставлял тёмные треугольники по углам (конфликт 10px-радиуса Slint с
/// нативным 8px-скруглением Windows). Вызывается один раз после первого show().
pub fn apply_flyout_dwm(hwnd: HWND, dark: bool) {
    let corner = dwm_set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
    let dark_ok = dwm_set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
    // COLORREF в формате 0x00BBGGRR: тёмная / светлая рамка 1px по контуру окна.
    let border: u32 = if dark { 0x003D_3D3D } else { 0x00D0_D0D0 };
    let border_ok = dwm_set(hwnd, DWMWA_BORDER_COLOR, border);
    tracing::info!(
        corner,
        dark_ok,
        border_ok,
        dark,
        "flyout DWM applied (corner+dark+border)"
    );
}

/// Settings (Win11): скругления углов (DWMWCP_ROUND) + immersive dark mode +
/// тонкая рамка. БЕЗ DWMWA_SYSTEMBACKDROP_TYPE (Mica): renderer-software рисует
/// в сплошной непрозрачный HWND, а Mica-backdrop делал клиентскую зона
/// прозрачной -> software-рендерерClearToBlack и контент пропадал (чёрное окно).
/// Вызывается после show(), когда HWND реален.
pub fn apply_settings_dwm(hwnd: HWND, dark: bool) -> bool {
    let corner = dwm_set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
    let dark_ok = dwm_set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
    // COLORREF 0x00BBGGRR: тёмная / светлая рамка 1px по контуру окна.
    let border: u32 = if dark { 0x003D_3D3D } else { 0x00D0_D0D0 };
    let border_ok = dwm_set(hwnd, DWMWA_BORDER_COLOR, border);
    tracing::info!(
        corner,
        dark_ok,
        border_ok,
        dark,
        "settings DWM applied (corner+dark+border, no backdrop)"
    );
    corner && dark_ok && border_ok
}

/// Обновить immersive dark mode при смене темы (окно уже создано).
pub fn set_dark_mode(hwnd: HWND, dark: bool) {
    let _ = dwm_set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
}

/// Ранний toolwindow-патч (до первого show): ставим `WS_EX_TOOLWINDOW` и снимаем
/// `WS_EX_APPWINDOW` без SW_HIDE/SW_SHOW. Вызывается сразу после создания HWND,
/// чтобы окно никогда не было normal app-window → не появляется кнопка в таскбаре.
pub fn set_toolwindow_style_early(hwnd: HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut style = ex & !(WS_EX_APPWINDOW.0);
        style |= WS_EX_TOOLWINDOW.0;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize);
        tracing::debug!(exstyle = format!("0x{:X}", style), "toolwindow style applied early");
    }
}

/// Flyout: toolwindow (не в Alt+Tab, не в таскбаре) + topmost. Снимаем
/// `WS_EX_APPWINDOW`, ставим `WS_EX_TOOLWINDOW | WS_EX_TOPMOST`. Если окно уже
/// показано — SW_HIDE → смена стилей → SetWindowPos(SWP_FRAMECHANGED) → SW_SHOW,
/// чтобы Windows применила новый стиль без пересоздания окна.
pub fn make_flyout_toolwindow_topmost(hwnd: HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut style = ex & !(WS_EX_APPWINDOW.0);
        style |= WS_EX_TOOLWINDOW.0;
        style |= WS_EX_TOPMOST.0;
        // Скрыть → сменить стили → применить (FRAMECHANGED) → показать заново.
        let _ = ShowWindow(hwnd, SW_HIDE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = ShowWindow(hwnd, SW_SHOW);
        tracing::info!(
            exstyle = format!("0x{:X}", style),
            "flyout toolwindow+topmost applied"
        );
    }
}

/// Физическая позиция flyout'а у панели задач (правый нижний угол work area
/// монитора под курсором, отступ 12px). `phys_w`/`phys_h` — физический размер
/// окна в пикселях; координаты клампятся в рабочую область. Возвращает `(x, y)`
/// — верхний левый угол в физических пикселях (для SetWindowPos).
pub fn flyout_position_near_taskbar(hwnd: HWND, phys_w: i32, phys_h: i32) -> (i32, i32) {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let hmon = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(hmon, &mut mi);
        let work = mi.rcWork;
        let pad = 12;
        let mut x = work.right - phys_w - pad;
        let mut y = work.bottom - phys_h - pad;
        // Кламп в рабочую область (окно не должно уходить за границы монитора).
        x = x.clamp(work.left, (work.right - phys_w).max(work.left));
        y = y.clamp(work.top, (work.bottom - phys_h).max(work.top));
        let dpi = GetDpiForWindow(hwnd);
        tracing::info!(
            dpi,
            scale = dpi as f32 / 96.0,
            work_area = format!(
                "{}x{} @({}, {})",
                work.right - work.left,
                work.bottom - work.top,
                work.left,
                work.top
            ),
            x,
            y,
            phys_w,
            phys_h,
            "flyout position computed"
        );
        (x, y)
    }
}

/// Показать flyout: позиционировать через SetWindowPos (физические координаты
/// и размер, без SWP_NOSIZE), поставить в foreground, залогировать показ.
/// Отметить момент показа в subclass-контексте (cooldown автоскрытия).
pub fn show_flyout_window(hwnd: HWND, x: i32, y: i32, phys_w: i32, phys_h: i32) {
    unsafe {
        // Ставим last_show_ms ДО показа: focus-loss (WM_ACTIVATEAPP deactivate /
        // WM_KILLFOCUS) срабатывает во время ShowWindow (окно из трея не активируется
        // из-за foreground lock), и cooldown должен покрыть этот первый focus-loss,
        // иначе flyout мгновенно скрывается сразу после открытия.
        SUBCLASS.with(|s| {
            if let Some(c) = s.borrow_mut().as_mut() {
                c.last_show_ms.set(now_ms());
            }
        });
        // SWP_NOACTIVATE не ставим: flyout должен активироваться (получить фокус),
        // иначе WM_ACTIVATEAPP(deactivate) гасит его сразу после показа.
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            phys_w,
            phys_h,
            SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
        tracing::info!(x, y, phys_w, phys_h, "flyout_show: positioned + shown");
    }
}

/// Освободить physical RAM: вытеснить рабочий набор процесса в file page. Вызывается
/// после скрытия Flyout и закрытия Settings, чтобы процесс в трее не держал
/// resident set (оверлеи/Slint-буферы выгружаются из working set).
pub fn trim_working_set() {
    unsafe {
        // SIZE_T = usize; (MAX, MAX) = выгрузить всё, что можно, без жёсткого минимума.
        // Флаги 0 — классический trim (аналог SetProcessWorkingSetSize(handle, -1, -1)).
        let _ = SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
        tracing::debug!("working set trimmed");
    }
}

/// Subclass'нуть wndproc flyout'а: при потере фокуса (клик в другое окно,
/// Alt+Tab) — вызвать `on_hide` (скрыть, не выходя из приложения).
pub fn subclass_hide_on_focus_loss(
    hwnd: HWND,
    on_hide: Arc<dyn Fn() + Send + Sync>,
    on_power_rescan: Arc<dyn Fn() + Send + Sync>,
) {
    unsafe {
        let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = flyout_wndproc;
        SUBCLASS.with(|s| {
            *s.borrow_mut() = Some(SubclassCtx {
                orig: SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc as isize),
                on_hide,
                on_power_rescan,
                last_show_ms: std::cell::Cell::new(0),
            });
        });
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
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
                    if QA_FLYOUT_PIN.load(std::sync::atomic::Ordering::SeqCst) {
                        tracing::info!("focus_lost: QA pin active, keeping flyout visible");
                    } else {
                        let now = now_ms();
                        // Cooldown от момента ПОКАЗА: не скрывать flyout сразу после открытия.
                        if now.saturating_sub(c.last_show_ms.get()) >= FOCUS_LOSS_COOLDOWN_MS {
                            tracing::info!("focus_lost: hiding flyout");
                            (c.on_hide)();
                        } else {
                            tracing::info!(
                                "focus_lost: within 350ms cooldown after show, ignoring"
                            );
                        }
                    }
                }
            });
        }
        WM_ACTIVATEAPP => {
            // wparam == 0 — приложение деактивировано (Alt+Tab и т.п.).
            if wparam.0 == 0 {
                SUBCLASS.with(|s| {
                    if let Some(c) = s.borrow().as_ref() {
                        if QA_FLYOUT_PIN.load(std::sync::atomic::Ordering::SeqCst) {
                            tracing::info!(
                                "focus_lost (app deactivate): QA pin active, keeping flyout"
                            );
                        } else {
                            let now = now_ms();
                            if now.saturating_sub(c.last_show_ms.get()) >= FOCUS_LOSS_COOLDOWN_MS {
                                tracing::info!("focus_lost (app deactivate): hiding flyout");
                                (c.on_hide)();
                            }
                        }
                    }
                });
            }
        }
        WM_POWERBROADCAST => {
            // PBT_APMRESUMECRITICAL=6, PBT_APMRESUMESUSPEND=7, PBT_APMRESUMEAUTOMATIC=0x12:
            // устройство вышло из сна — отложенный (~2 c) rescan мониторов.
            const PBT_APMRESUMECRITICAL: usize = 6;
            const PBT_APMRESUMESUSPEND: usize = 7;
            const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
            let pbt = wparam.0 as usize;
            if pbt == PBT_APMRESUMECRITICAL
                || pbt == PBT_APMRESUMESUSPEND
                || pbt == PBT_APMRESUMEAUTOMATIC
            {
                tracing::info!("power: resume (pbt={pbt}), schedule delayed rescan");
                SUBCLASS.with(|s| {
                    if let Some(c) = s.borrow().as_ref() {
                        let cb = c.on_power_rescan.clone();
                        // Отложенный rescan в отдельном потоке: не блокировать wndproc.
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_secs(2));
                            cb();
                        });
                    }
                });
            }
        }
        WM_DISPLAYCHANGE => {
            // Сменилось разрешение/монитор — отложенный rescan (устройства ещё
            // перенастраиваются после смены режима).
            tracing::info!("display change, schedule delayed rescan");
            SUBCLASS.with(|s| {
                if let Some(c) = s.borrow().as_ref() {
                    let cb = c.on_power_rescan.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        cb();
                    });
                }
            });
        }
        WM_WINDOWPOSCHANGED => {
            // winit при каждом set_window_flags (show/hide/focus) делает
            // SetWindowLongW(GWL_EXSTYLE, …WS_EX_APPWINDOW…) + SetWindowPos(FRAMECHANGED),
            // сбрасывая наш WS_EX_TOOLWINDOW → окно становится app-window с кнопкой в таскбаре.
            // Пере-применяем TOOLWINDOW на WM_WINDOWPOSCHANGED. SetWindowLongPtrW(EXSTYLE)
            // само WM_WINDOWPOSCHANGED не посылает → рекурсии нет.
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 == 0 || ex & WS_EX_APPWINDOW.0 != 0 {
                set_toolwindow_style_early(hwnd);
            }
        }
        _ => {}
    }
    // Копируем orig из borrow и ОСВОБОЖДАЕМ guard до CallWindowProcW: иначе
    // рекурсивный вызов (winit -> dispatch -> night-toggled -> refresh ->
    // show_flyout_window -> SUBCLASS.borrow_mut()) паникует «RefCell already borrowed».
    let orig = SUBCLASS.with(|s| s.borrow().as_ref().map(|c| c.orig));
    match orig {
        Some(o) => {
            let orig: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
                std::mem::transmute(o);
            CallWindowProcW(Some(orig), hwnd, msg, wparam, lparam)
        }
        None => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Subclass'нуть wndproc окна меню трея: при потере фокуса / деактивации
/// приложения — скрыть меню (аналог flyout, но свой thread-local контекст).
pub fn subclass_menu_hide_on_focus_loss(
    hwnd: HWND,
    on_hide: Arc<dyn Fn() + Send + Sync>,
    on_power_rescan: Arc<dyn Fn() + Send + Sync>,
) {
    unsafe {
        let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = menu_wndproc;
        MENU_SUBCLASS.with(|s| {
            *s.borrow_mut() = Some(SubclassCtx {
                orig: SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc as isize),
                on_hide,
                on_power_rescan,
                last_show_ms: std::cell::Cell::new(0),
            });
        });
    }
}

unsafe extern "system" fn menu_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KILLFOCUS => {
            MENU_SUBCLASS.with(|s| {
                if let Some(c) = s.borrow().as_ref() {
                    tracing::info!("menu focus_lost: hiding");
                    (c.on_hide)();
                }
            });
        }
        WM_ACTIVATEAPP => {
            if wparam.0 == 0 {
                MENU_SUBCLASS.with(|s| {
                    if let Some(c) = s.borrow().as_ref() {
                        tracing::info!("menu app deactivate: hiding");
                        (c.on_hide)();
                    }
                });
            }
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            // Клик при захвате мыши (SetCapture в show_menu_window): если вне rect
            // меню — закрываем; внутри — ReleaseCapture, клик обработает Slint.
            unsafe {
                let _ = ReleaseCapture();
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                let (px, py) = cursor_pos();
                if px < r.left || px >= r.right || py < r.top || py >= r.bottom {
                    tracing::info!("menu click outside rect: hiding");
                    MENU_SUBCLASS.with(|s| {
                        if let Some(c) = s.borrow().as_ref() {
                            (c.on_hide)();
                        }
                    });
                }
            }
        }
        WM_WINDOWPOSCHANGED => {
            // Аналог flyout: пере-применяем TOOLWINDOW после winit EXSTYLE-reset.
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 == 0 || ex & WS_EX_APPWINDOW.0 != 0 {
                set_toolwindow_style_early(hwnd);
            }
        }
        _ => {}
    }
    // Аналогично flyout: освобождаем borrow до CallWindowProcW.
    let orig = MENU_SUBCLASS.with(|s| s.borrow().as_ref().map(|c| c.orig));
    match orig {
        Some(o) => {
            let orig: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
                std::mem::transmute(o);
            CallWindowProcW(Some(orig), hwnd, msg, wparam, lparam)
        }
        None => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Принудительно ставит sun-иконку в заголовок окна Settings (WM_SETICON SMALL+BIG).
/// winit не трогает иконку (Slint не передаёт window_icon, класс имеет hIconSm=0),
/// поэтому одного WM_SETICON достаточно — она не будет перебитa.
pub fn force_settings_icon(hwnd: HWND) {
    unsafe {
        let icon = cached_sun_icon();
        if icon.is_invalid() {
            tracing::warn!("force_settings_icon: sun icon invalid, skip");
            return;
        }
        use windows::Win32::Foundation::{LPARAM, WPARAM as W};
        use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_SETICON};
        let r0 = SendMessageW(hwnd, WM_SETICON, Some(W(0)), Some(LPARAM(icon.0 as isize)));
        let r1 = SendMessageW(hwnd, WM_SETICON, Some(W(1)), Some(LPARAM(icon.0 as isize)));
        tracing::info!(
            "force_settings_icon: WM_SETICON applied hwnd={:?} icon={:?} r0={:?} r1={:?}",
            hwnd, icon, r0, r1
        );
    }
}

/// Subclass'нуть окно Settings: на каждом WM_WINDOWPOSCHANGED принудительно
/// держим toolwindow exstyle (нет кнопки в таскбаре) + sun-иконку (WM_SETICON).
/// winit асинхронно сбрасывает их после show/focus — перебиваем непрерывно.
pub fn subclass_settings_popup(hwnd: HWND) {
    unsafe {
        tracing::info!("settings subclass applied hwnd={:?}", hwnd);
        let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            settings_wndproc;
        SETTINGS_SUBCLASS.with(|s| {
            *s.borrow_mut() = Some(SubclassCtx {
                orig: SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc as isize),
                on_hide: Arc::new(|| {}),
                on_power_rescan: Arc::new(|| {}),
                last_show_ms: std::cell::Cell::new(0),
            });
        });
    }
}

unsafe extern "system" fn settings_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_WINDOWPOSCHANGED => {
            // Toolwindow: убрать APPWINDOW, добавить TOOLWINDOW (idempotent).
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 == 0 || ex & WS_EX_APPWINDOW.0 != 0 {
                set_toolwindow_style_early(hwnd);
            }
            // Форс-центрирование на work area монитора с курсором (перебиваем
            // дефолтную позицию winit/Slint — иначе окно в левом-верхнем углу).
            center_settings_position(hwnd);
            // Sun-иконка: WM_SETICON перебивает дефолтную winit-иконку. Кеш HICON —
            // дёргать create_app_icon на каждом poschange дорого.
            let icon = cached_sun_icon();
            tracing::info!(
                "settings wndproc WM_WINDOWPOSCHANGED: exstyle={:#x} icon_valid={}",
                ex,
                !icon.is_invalid()
            );
            if !icon.is_invalid() {
                use windows::Win32::Foundation::{LPARAM, WPARAM as W};
                use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_SETICON};
                let _ = SendMessageW(hwnd, WM_SETICON, Some(W(0)), Some(LPARAM(icon.0 as isize)));
                let _ = SendMessageW(hwnd, WM_SETICON, Some(W(1)), Some(LPARAM(icon.0 as isize)));
                tracing::info!("settings WM_SETICON sun applied hwnd={:?} icon={:?}", hwnd, icon);
            }
        }
        _ => {}
    }
    let orig = SETTINGS_SUBCLASS.with(|s| s.borrow().as_ref().map(|c| c.orig));
    match orig {
        Some(o) => {
            let orig: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
                std::mem::transmute(o);
            CallWindowProcW(Some(orig), hwnd, msg, wparam, lparam)
        }
        None => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Показать окно меню трея у курсора (physical px) + DWM-скругление/бордер.
pub fn show_menu_window(hwnd: HWND, x: i32, y: i32, phys_w: i32, phys_h: i32) {
    unsafe {
        // Активируем меню (не NOACTIVATE): toolwindow получает фокус через
        // SetForegroundWindow (ПКМ по трею — user gesture, foreground lock снят),
        // тогда WM_KILLFOCUS приходит при клике вне → меню закрывается.
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            phys_w,
            phys_h,
            SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
        // Захват мыши: любой клик (вне меню) приходит нам → закрываем меню.
        let _ = SetCapture(hwnd);
        tracing::info!(x, y, phys_w, phys_h, "menu_show: positioned + shown + captured");
    }
}

/// Установить иконку-солнце на окно (WM_SETICON: ICON_SMALL + ICON_BIG).
/// Используется для Settings (заголовок/alt-tab). Цвет контрастен теме таскбара.
pub fn set_window_sun_icon(hwnd: HWND) {
    unsafe {
        let hicon = monitor_core::windows::tray::create_app_icon();
        if hicon.is_invalid() {
            return;
        }
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_SETICON};
        // wParam: 0 = ICON_SMALL, 1 = ICON_BIG.
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(0)),
            Some(LPARAM(hicon.0 as isize)),
        );
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(1)),
            Some(LPARAM(hicon.0 as isize)),
        );
    }
}

/// Позиция курсора в физических пикселях (для позиционирования меню у курсора).
pub fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

/// Активировать окно (foreground) — чтобы focus-loss subclass не скрыл его сразу.
pub fn set_foreground(hwnd: HWND) {
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
}

// QA: когда true — flyout не автоскрывается по потере фокуса/деактивации
// приложения (иначе окно исчезает до скриншота). Ставится через --ui-show flyout.
pub static QA_FLYOUT_PIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_qa_flyout_pin(v: bool) {
    QA_FLYOUT_PIN.store(v, std::sync::atomic::Ordering::SeqCst);
}

/// QA: реальный OS-клик (SendInput, абсолютные координаты виртуального десктопа)
/// по пилюле «Ночь / Sub-Zero» в flyout. Идёт через полный путь реального клика:
/// OS inject -> WM_MOUSEMOVE/WM_LBUTTONDOWN/UP -> flyout_wndproc ->
/// CallWindowProcW -> winit -> dispatch -> night-toggled -> refresh() ->
/// show_flyout_window -> SUBCLASS.borrow_mut(). Воспроизводит краш «RefCell
/// already borrowed» (борроу wndproc держался через CallWindowProcW).
/// Вызывать когда flyout показан и в foreground (on_force_flyout).
pub fn qa_click_flyout_pill() {
    unsafe {
        let hwnd = match find_hwnd_by_title("LumaRust") {
            Some(h) => h,
            None => {
                tracing::warn!("qa_click_flyout_pill: flyout hwnd not found");
                return;
            }
        };
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            tracing::warn!("qa_click_flyout_pill: GetWindowRect failed");
            return;
        }
        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let phys_h = rect.bottom - rect.top;
        // Экранная physical-позиция центра пилюли: локальные logical (90, h-26).
        let sx = rect.left + (90.0 * scale) as i32;
        let sy = rect.top + (phys_h - (26.0 * scale) as i32);
        // Абсолютные координаты виртуального десктопа (0..65535) для SendInput.
        let vx0 = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy0 = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        let ax = (((sx - vx0) as f32) * 65535.0 / (vw as f32)).round() as i32;
        let ay = (((sy - vy0) as f32) * 65535.0 / (vh as f32)).round() as i32;
        let inputs = [
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: ax,
                        dy: ay,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_LEFTDOWN,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_LEFTUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        let sent = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        tracing::info!(
            ?rect,
            dpi,
            scale,
            sx,
            sy,
            ax,
            ay,
            sent,
            "qa_click_flyout_pill: SendInput click"
        );
    }
}

/// Центрировать окно Settings на work area монитора с курсором + перевести в
/// foreground (SW_RESTORE + HWND_TOP + SetForegroundWindow). Вызывается при
/// открытии Settings, чтобы окно появлялось в центре экрана пользователя.
pub fn focus_and_center_settings(hwnd: HWND) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut work = RECT::default();
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            work = mi.rcWork;
        }
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        let avail_w = (work.right - work.left).max(w);
        let avail_h = (work.bottom - work.top).max(h);
        let cx = work.left + (avail_w - w) / 2;
        let cy = work.top + (avail_h - h) / 2;
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), cx, cy, w, h, SWP_NOACTIVATE);
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
        tracing::info!(
            cx,
            cy,
            w,
            h,
            "settings centered on cursor monitor work area"
        );
    }
}

/// Центрирует окно Settings на work area монитора под курсором (position-only,
/// без foreground/restore). Вызывается из subclass на WM_WINDOWPOSCHANGED, чтобы
/// перебить дефолтную позицию winit/Slint (окно иначе висит в левом-верхнем углу).
/// Guard: двигает только если реально смещено — иначе рекурсия WM_WINDOWPOSCHANGED.
pub fn center_settings_position(hwnd: HWND) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut work = RECT::default();
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            work = mi.rcWork;
        }
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        if w <= 0 || h <= 0 {
            return;
        }
        let avail_w = (work.right - work.left).max(w);
        let avail_h = (work.bottom - work.top).max(h);
        let cx = work.left + (avail_w - w) / 2;
        let cy = work.top + (avail_h - h) / 2;
        // Двигаем только если окно реально не в целевой позиции (защита от рекурсии).
        if r.left != cx || r.top != cy {
            tracing::info!("settings center move: from=({},{}) to=({},{})", r.left, r.top, cx, cy);
            SetWindowPos(hwnd, Some(HWND_TOP), cx, cy, w, h, SWP_NOACTIVATE);
        }
    }
}

/// Settings как popup: toolwindow (нет кнопки-приложения в таскбаре) + центрирование
/// на work area монитора с курсором + sun-иконка. winit асинхронно переставляет
/// exstyle/position/icon после show() → применяем сразу И отложенно (см. main.rs).
pub fn apply_settings_popup_full(hwnd: HWND) {
    unsafe {
        // Toolwindow: убрать WS_EX_APPWINDOW, добавить WS_EX_TOOLWINDOW + TOPMOST.
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let nex = (ex & !WS_EX_APPWINDOW.0) | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0;
        if nex != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, nex as isize);
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            tracing::debug!(exstyle = format!("0x{:X}", nex), "settings toolwindow applied");
        }
        // Центрирование на work area монитора с курсором + foreground.
        focus_and_center_settings(hwnd);
        // Sun-иконка (WM_SETICON) — перебиваем дефолтную winit-иконку.
        set_window_sun_icon(hwnd);
    }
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

// === Системный акцент и тема Windows (Блок 2) ===

const ACCENT_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent";
/// Фолбэк акцента: HKCU\Software\Microsoft\Windows\DWM → AccentColor.
const DWM_ACCENT_KEY: &str = "Software\\Microsoft\\Windows\\DWM";
/// Системная тема: AppsUseLightTheme.
const PERSONALIZE_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

/// Открыть подиндекс HKCU для чтения. None, если ключ не найден.
fn open_hkcu_read(sub: &str) -> Option<HKEY> {
    unsafe {
        let wide: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
        let mut key = HKEY::default();
        let err = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wide.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        );
        if err.0 == 0 {
            Some(key)
        } else {
            None
        }
    }
}

/// Реальная системная тема: `AppsUseLightTheme` (0 = Dark, 1 = Light).
/// По умолчанию dark (0), если реестр недоступен.
pub fn read_system_theme() -> i32 {
    let Some(key) = open_hkcu_read(PERSONALIZE_KEY) else {
        return 0;
    };
    unsafe {
        let name: Vec<u16> = "AppsUseLightTheme"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut val = 0u32;
        let mut size = 4u32;
        let mut vtype = REG_VALUE_TYPE(0);
        let err = RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut vtype),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(key);
        if err.0 != 0 {
            return 0;
        }
        if val == 1 {
            1
        } else {
            0
        }
    }
}

/// Системный акцент Windows (RGB). `dark` — вариант для тёмного фона.
/// AccentPalette (32 байта, 8 цветов R,G,B,A): тёмная тема — AccentLight2
/// (байты 4..7), светлая — AccentDark1 (байты 16..19). Фолбэк 1: DWM
/// AccentColor (0xAABBGGRR). Фолбэк 2: #60CDFF (dark) / #005FB8 (light).
pub fn read_system_accent(dark: bool) -> (u8, u8, u8) {
    if let Some(c) = read_accent_palette(dark) {
        return c;
    }
    if let Some(c) = read_dwm_accent_color() {
        return c;
    }
    if dark {
        (0x60, 0xCD, 0xFF)
    } else {
        (0x00, 0x5F, 0xB8)
    }
}

fn read_accent_palette(dark: bool) -> Option<(u8, u8, u8)> {
    let key = open_hkcu_read(ACCENT_KEY)?;
    unsafe {
        let name: Vec<u16> = "AccentPalette"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut data = [0u8; 32];
        let mut size = 32u32;
        let mut vtype = REG_VALUE_TYPE(0);
        let err = RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut vtype),
            Some(data.as_mut_ptr()),
            Some(&mut size),
        );
        let _ = RegCloseKey(key);
        if err.0 != 0 || vtype != REG_BINARY || size < 20 {
            return None;
        }
        let off = if dark { 4usize } else { 16usize };
        Some((data[off], data[off + 1], data[off + 2]))
    }
}

/// Фолбэк акцента: HKCU\Software\Microsoft\Windows\DWM → AccentColor (0xAABBGGRR).
fn read_dwm_accent_color() -> Option<(u8, u8, u8)> {
    let key = open_hkcu_read(DWM_ACCENT_KEY)?;
    unsafe {
        let name: Vec<u16> = "AccentColor"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut val = 0u32;
        let mut size = 4u32;
        let mut vtype = REG_VALUE_TYPE(0);
        let err = RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut vtype),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(key);
        if err.0 != 0 || vtype != REG_DWORD {
            return None;
        }
        Some((
            (val & 0xFF) as u8,
            ((val >> 8) & 0xFF) as u8,
            ((val >> 16) & 0xFF) as u8,
        ))
    }
}

/// Контрастный текст поверх акцента по яркости: luma > 150 → чёрный, иначе белый.
pub fn on_accent_for(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let luma = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
    if luma > 150.0 {
        (0x00, 0x00, 0x00)
    } else {
        (0xFF, 0xFF, 0xFF)
    }
}
