//! Программное затемнение: borderless layered-window поверх каждого дисплея.
//!
//! Все оверлейные `HWND` создаются и изменяются на **одном выделенном OS-потоке**
//! с Win32 message loop (общем с hidden message-window для `WM_DISPLAYCHANGE` /
//! `WM_ENDSESSION` / `WM_POWERBROADCAST`). Команды на установку alpha / скрытие /
//! пересчёт координат передаются в этот поток через канал + `PostMessageW` для
//! мгновенного пробуждения `GetMessageW`.
//!
//! Стили оверлея: `WS_POPUP` (без рамок) + чёрная кисть `BLACK_BRUSH` в
//! `WNDCLASSEXW`; ex-стили `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST |
//! WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`. Alpha задаётся через
//! `SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA)` с жёстким
//! клампом `alpha <= 217` (85%).

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::core::BSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, GetStockObject, BLACK_BRUSH, HBRUSH, MONITORINFOEXW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, SetLayeredWindowAttributes, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST, LWA_ALPHA, MSG, SWP_NOACTIVATE,
    SW_HIDE, SW_SHOW, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_HOTKEY,
    WM_POWERBROADCAST, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::models::MonitorId;

/// Имя окна класса оверлеев.
const CLASS_NAME: &str = "LumaRustOverlay";
/// Имя окна-заголовка (не видно, нужен только для message loop).
const HIDDEN_NAME: &str = "LumaRustHidden";
/// Кастомное сообщение для пробуждения message loop выделенного потока.
const WM_APP_CMD: u32 = WM_APP + 1;
/// Жёсткий кламп alpha оверлея: 217 ≈ 85% (больше — экран уходит в полную черноту).
const MAX_ALPHA: u8 = 217;
/// Id глобального hotkey аварийного сброса (Ctrl+Alt+Shift+0).
const HOTKEY_ID: i32 = 1;
/// Виртуальный код клавиши `0` (основная клавиатура).
const RESET_VK: u32 = 0x30;

/// Команды из async-части (daemon) в выделенный Win32-поток.
pub enum OverlayCmd {
    /// Установить яркость: alpha = (100 - brightness) * 217 / 100; при 100% — скрыть.
    SetBrightness { id: MonitorId, brightness: u8 },
    /// Установить alpha напрямую (0..=217).
    SetAlpha { id: MonitorId, alpha: u8 },
    /// Показать оверлей (SW_SHOW).
    Show { id: MonitorId },
    /// Скрыть оверлей (SW_HIDE).
    Hide { id: MonitorId },
    /// Пересчитать rect всех оверлеев под текущую конфигурацию дисплеев.
    Recompute,
    /// Завершить поток (WM_QUIT).
    Shutdown,
    /// Аварийный сброс: скрыть все оверлеи и обнулить alpha.
    ResetAll,
}

/// HWND-обёртка с unsafe Send/Sync: нужна, чтобы `Runtime` (со статическим Mutex)
/// был Send. Все вызовы Win32 идут на одном выделенном потоке, поэтому гонки нет.
pub(crate) struct SyncHwnd(HWND);
// SAFETY: HWND используется только на выделенном Win32-потоке; кросс-поток только через канал.
unsafe impl Send for SyncHwnd {}
// SAFETY: см. Send — состояние читается/пишется под Mutex на одном потоке.
unsafe impl Sync for SyncHwnd {}

/// Оверлейное окно одного монитора.
struct OverlayWin {
    hwnd: SyncHwnd,
    rect: RECT,
}

/// Состояние выделенного потока (доступно из wndproc через глобальный static).
struct Runtime {
    overlays: HashMap<MonitorId, OverlayWin>,
    cmd_rx: mpsc::Receiver<OverlayCmd>,
}

// Один выделенный поток на процесс => глобальное состояние допустимо.
static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();

/// Менеджер оверлеев: асинхронная ручка поверх выделенного Win32-потока.
pub struct OverlayManager {
    cmd_tx: mpsc::Sender<OverlayCmd>,
    hidden: SyncHwnd,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl OverlayManager {
    /// Запустить выделенный поток, создать скрытое message-window и оверлеи
    /// для всех мониторов (изначально скрыты, alpha 0).
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        // HWND не Send, поэтому передаём его как isize (сырое значение).
        let (hwnd_tx, hwnd_rx) = mpsc::channel::<isize>();
        let thread = std::thread::spawn(move || {
            // SAFETY: весь Win32-код оверлеев изолирован здесь, на выделенном потоке.
            unsafe {
                run_overlay_thread(cmd_rx, hwnd_tx);
            }
        });
        // Поток отправляет hidden_hwnd как isize после инициализации; при сбое — null HWND.
        let hidden = SyncHwnd(HWND(hwnd_rx.recv().unwrap_or(0) as *mut std::ffi::c_void));
        Self {
            cmd_tx,
            hidden,
            thread: Some(thread),
        }
    }

    /// Отправить команду в выделенный поток и разбудить его message loop.
    fn send(&self, cmd: OverlayCmd) {
        let _ = self.cmd_tx.send(cmd);
        // SAFETY: PostMessageW потокобезопасен; пробуждение GetMessageW выделенного потока.
        unsafe {
            let _ = PostMessageW(Some(self.hidden.0), WM_APP_CMD, WPARAM(0), LPARAM(0));
        }
    }

    pub fn set_brightness(&self, id: &MonitorId, brightness: u8) {
        self.send(OverlayCmd::SetBrightness {
            id: id.clone(),
            brightness,
        });
    }

    pub fn set_alpha(&self, id: &MonitorId, alpha: u8) {
        self.send(OverlayCmd::SetAlpha {
            id: id.clone(),
            alpha: alpha.min(MAX_ALPHA),
        });
    }

    pub fn show(&self, id: &MonitorId) {
        self.send(OverlayCmd::Show { id: id.clone() });
    }

    pub fn hide(&self, id: &MonitorId) {
        self.send(OverlayCmd::Hide { id: id.clone() });
    }

    pub fn recompute(&self) {
        self.send(OverlayCmd::Recompute);
    }

    /// Аварийный сброс: скрыть все оверлеи и обнулить alpha.
    pub fn reset_all(&self) {
        self.send(OverlayCmd::ResetAll);
    }

    pub fn shutdown(&self) {
        self.send(OverlayCmd::Shutdown);
    }
}

impl Default for OverlayManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for OverlayManager {
    fn drop(&mut self) {
        // Корректно завершаем выделенный поток: WM_QUIT + join (окна уничтожаются в cleanup).
        self.shutdown();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Alpha оверлея для данной яркости: чем ниже яркость — тем плотнее чёрный оверлей.
/// brightness 100% -> alpha 0 (скрыт), 0% -> alpha 217 (кламп 85%).
fn alpha_for_brightness(brightness: u8) -> u8 {
    let dim = 100u32.saturating_sub(u32::from(brightness));
    (dim * 217 / 100).min(217) as u8
}

/// Id оверлея монитора по GDI-имени устройства (`\\.\DISPLAY1`).
fn overlay_id(device: &str) -> MonitorId {
    MonitorId::new(format!("overlay|{device}"))
}

fn runtime() -> MutexGuard<'static, Runtime> {
    RUNTIME
        .get()
        .expect("overlay runtime initialised")
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Главный цикл выделенного потока: регистрация класса, скрытое message-window,
/// оверлеи для всех мониторов, message loop, очистка.
unsafe fn run_overlay_thread(cmd_rx: mpsc::Receiver<OverlayCmd>, hwnd_tx: mpsc::Sender<isize>) {
    let class_name = BSTR::from(CLASS_NAME);
    let hidden_name = BSTR::from(HIDDEN_NAME);

    // SAFETY: GetModuleHandleW(None) возвращает хендл модуля exe; практически не падает.
    let hinstance = GetModuleHandleW(None)
        .map(|h| windows::Win32::Foundation::HINSTANCE(h.0))
        .unwrap_or_default();

    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES(0),
        lpfnWndProc: Some(overlay_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: Default::default(),
        hCursor: Default::default(),
        // Чёрная кисть фонит окно оверлея (чистый чёрный RGB(0,0,0)).
        hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
        lpszMenuName: windows::core::PCWSTR::null(),
        lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
        hIconSm: Default::default(),
    };
    RegisterClassExW(&class);

    // Скрытое message-window: принимает WM_DISPLAYCHANGE / WM_ENDSESSION /
    // WM_POWERBROADCAST и WM_APP_CMD (пробуждение для обработки команд).
    let hidden = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        &class_name,
        &hidden_name,
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(hinstance),
        None,
    )
    .unwrap_or_default();
    let _ = ShowWindow(hidden, SW_HIDE);

    // Глобальный hotkey аварийного сброса: Ctrl+Alt+Shift+0. Привязан к hidden-окну
    // этого же потока, поэтому WM_HOTKEY придёт в его message loop.
    let _ = RegisterHotKey(
        Some(hidden),
        HOTKEY_ID,
        MOD_CONTROL | MOD_ALT | MOD_SHIFT,
        RESET_VK,
    );

    let _ = RUNTIME.set(Mutex::new(Runtime {
        overlays: HashMap::new(),
        cmd_rx,
    }));

    // Создать оверлей для каждого монитора (изначально скрыт, alpha 0).
    create_overlays(&mut runtime(), hinstance);

    let _ = hwnd_tx.send(hidden.0 as isize);

    // Message loop выделенного потока.
    let mut msg = MSG::default();
    loop {
        let ret = GetMessageW(&mut msg, None, 0, 0);
        // ret.0: 1 = сообщение, 0 = WM_QUIT, -1 = ошибка.
        if ret.0 <= 0 {
            break;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    // Очистка: уничтожить все оверлеи и скрытое окно.
    let rt = runtime();
    for win in rt.overlays.values() {
        let _ = DestroyWindow(win.hwnd.0);
    }
    let _ = DestroyWindow(hidden);
}

///WndProc общих окон (скрытое message-window + оверлеи).
unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: RUNTIME инициализирован до message loop; wndproc вызывается на выделенном потоке.
    if let Some(rt) = RUNTIME.get() {
        let mut rt = rt.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match msg {
            WM_APP_CMD => apply_commands(&mut rt),
            // Пересчёт rect оверлеев при смене конфигурации дисплеев / DPI.
            WM_DISPLAYCHANGE | WM_POWERBROADCAST => recompute_all(&mut rt),
            // Аварийный сброс по глобальному hotkey Ctrl+Alt+Shift+0.
            WM_HOTKEY if wparam.0 == HOTKEY_ID as usize => reset_overlays(&mut rt),
            WM_ENDSESSION => {
                // Сессия завершается: корректно выходим из message loop.
                PostQuitMessage(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Обработать накопленные команды (вызывается по WM_APP_CMD).
unsafe fn apply_commands(rt: &mut Runtime) {
    while let Ok(cmd) = rt.cmd_rx.try_recv() {
        match cmd {
            OverlayCmd::SetBrightness { id, brightness } => {
                if let Some(win) = rt.overlays.get(&id) {
                    let alpha = alpha_for_brightness(brightness);
                    let _ = SetLayeredWindowAttributes(win.hwnd.0, COLORREF(0), alpha, LWA_ALPHA);
                    if brightness >= 100 {
                        let _ = ShowWindow(win.hwnd.0, SW_HIDE);
                    } else {
                        let _ = ShowWindow(win.hwnd.0, SW_SHOW);
                    }
                }
            }
            OverlayCmd::SetAlpha { id, alpha } => {
                if let Some(win) = rt.overlays.get(&id) {
                    let _ = SetLayeredWindowAttributes(
                        win.hwnd.0,
                        COLORREF(0),
                        alpha.min(MAX_ALPHA),
                        LWA_ALPHA,
                    );
                }
            }
            OverlayCmd::Show { id } => {
                if let Some(win) = rt.overlays.get(&id) {
                    let _ = ShowWindow(win.hwnd.0, SW_SHOW);
                }
            }
            OverlayCmd::Hide { id } => {
                if let Some(win) = rt.overlays.get(&id) {
                    let _ = ShowWindow(win.hwnd.0, SW_HIDE);
                }
            }
            OverlayCmd::Recompute => recompute_all(rt),
            OverlayCmd::Shutdown => PostQuitMessage(0),
            OverlayCmd::ResetAll => reset_overlays(rt),
        }
    }
}

/// Скрыть все оверлеи и обнулить alpha (аварийный сброс: hotkey / ResetAll).
unsafe fn reset_overlays(rt: &mut Runtime) {
    for win in rt.overlays.values() {
        let _ = SetLayeredWindowAttributes(win.hwnd.0, COLORREF(0), 0, LWA_ALPHA);
        let _ = ShowWindow(win.hwnd.0, SW_HIDE);
    }
}

/// Создать оверлейные окна для всех мониторов (по HMONITOR -> rcMonitor + szDevice).
unsafe fn create_overlays(rt: &mut Runtime, hinstance: windows::Win32::Foundation::HINSTANCE) {
    let handles = super::display::enumerate_monitor_handles();
    for hmonitor in handles {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: GetMonitorInfoW заполняет MONITORINFOEXW (monitorInfo + szDevice).
        // BOOL: 0 = сбой, пропускаем монитор.
        if GetMonitorInfoW(hmonitor, std::ptr::addr_of_mut!(mi.monitorInfo).cast()).0 == 0 {
            continue;
        }
        let device = super::wide_to_string(&mi.szDevice);
        let id = overlay_id(&device);
        let r = mi.monitorInfo.rcMonitor;

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            &BSTR::from(CLASS_NAME),
            &BSTR::from(CLASS_NAME),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(hinstance),
            None,
        );
        if let Ok(hwnd) = hwnd {
            // Исключить оверлей из захвата экрана; при unsupported — warn и продолжаем.
            if let Err(e) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
                tracing::warn!(%e, %device, "SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) unsupported");
            }
            // Начальное состояние: скрыт (яркость 100%).
            let _ = ShowWindow(hwnd, SW_HIDE);
            rt.overlays.insert(
                id,
                OverlayWin {
                    hwnd: SyncHwnd(hwnd),
                    rect: r,
                },
            );
        }
    }
}

/// Пересчитать rect всех оверлеев под текущую конфигурация дисплеев (WM_DISPLAYCHANGE).
unsafe fn recompute_all(rt: &mut Runtime) {
    let handles = super::display::enumerate_monitor_handles();
    for hmonitor in handles {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, std::ptr::addr_of_mut!(mi.monitorInfo).cast()).0 == 0 {
            continue;
        }
        let device = super::wide_to_string(&mi.szDevice);
        let id = overlay_id(&device);
        if let Some(win) = rt.overlays.get_mut(&id) {
            let r = mi.monitorInfo.rcMonitor;
            win.rect = r;
            let _ = SetWindowPos(
                win.hwnd.0,
                Some(HWND_TOPMOST),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE,
            );
        }
    }
}
