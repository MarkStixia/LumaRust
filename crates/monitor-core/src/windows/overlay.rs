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
    BeginPaint, EndPaint, FillRect, GetMonitorInfoW, GetStockObject, BLACK_BRUSH, HBRUSH,
    MONITORINFOEXW, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetLayeredWindowAttributes,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST, LWA_ALPHA,
    MSG, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_APP,
    WM_DISPLAYCHANGE, WM_ENDSESSION, WM_ERASEBKGND, WM_HOTKEY, WM_PAINT, WM_POWERBROADCAST,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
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
    /// Окно сейчас видимо (SW_SHOW). Нужен, чтобы ShowWindow вызывался только на
    /// переходе hidden->visible, а не на каждом шаге ползунка (иначе чёрное мерцание).
    visible: bool,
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
        // Поток отправляет hidden_hwnd как isize после инициализации. Если поток завис
        // или упал — не блокируем вызывающий поток навсегда: таймаут 3с, оверлеи отключаются.
        let hidden_raw = hwnd_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap_or(0);
        let hidden = SyncHwnd(HWND(hidden_raw as *mut std::ffi::c_void));
        if hidden_raw == 0 {
            tracing::warn!("overlay thread did not initialise within 3s; overlays disabled");
        }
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

/// Кратковременно заблокировать RUNTIME и выполнить `f`. Lock освобождается до
/// любых реентерабельных Win32-вызовов: `CreateWindowExW`/`ShowWindow`/`SetWindowPos`
/// синхронно шлют сообщения в `overlay_wndproc`, который снова берёт этот же мьютекс
/// (не-реентерабельный) — удержание lock через них вечно блокирует поток.
unsafe fn with_runtime<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    let mut guard = runtime();
    f(&mut guard)
}

/// HWND оверлея по id: краткая блокировка, HWND копируется, lock освобождается.
unsafe fn overlay_hwnd(id: &MonitorId) -> Option<HWND> {
    with_runtime(|rt| rt.overlays.get(id).map(|w| w.hwnd.0))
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
    create_overlays(hinstance);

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
    // RUNTIME-lock НЕ удерживается через Win32-вызовы: CreateWindowExW/ShowWindow/
    // SetWindowPos синхронно реентерятся в этот wndproc (WM_CREATE/WM_SHOWWINDOW/
    // WM_WINDOWPOSCHANGING), и повторный lock того же мьютекса навсегда бы заблокировал
    // поток. Каждый хелпер берёт lock только на время мутации состояния.
    match msg {
        WM_APP_CMD => drain_commands(),
        WM_DISPLAYCHANGE | WM_POWERBROADCAST => recompute_all(),
        WM_HOTKEY if wparam.0 == HOTKEY_ID as usize => reset_overlays(),
        WM_ENDSESSION => {
            // Сессия завершается: корректно выходим из message loop.
            PostQuitMessage(0);
        }
        // Не стирать фоном (иначе белая вспышка до WM_PAINT).
        WM_ERASEBKGND => return LRESULT(1),
        // Заливка чёрной кистью: оверлей — чистый чёрный RGB(0,0,0) под alpha-композитом.
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            FillRect(hdc, &rc, HBRUSH(GetStockObject(BLACK_BRUSH).0));
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(1);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Слить накопленные команды (краткий lock на drain) и обработать их без удержания
/// lock через реентерабельные Win32-вызовы.
unsafe fn drain_commands() {
    let cmds: Vec<OverlayCmd> = with_runtime(|rt| {
        let mut v = Vec::new();
        while let Ok(cmd) = rt.cmd_rx.try_recv() {
            v.push(cmd);
        }
        v
    });
    for cmd in cmds {
        apply_command(cmd);
    }
}

unsafe fn apply_command(cmd: OverlayCmd) {
    match cmd {
        OverlayCmd::SetBrightness { id, brightness } => {
            // Жёсткий кламп: alpha никогда не уходит в 255 (полная чернота) — максимум 217.
            let alpha = alpha_for_brightness(brightness).min(MAX_ALPHA);
            if let Some(hwnd) = overlay_hwnd(&id) {
                let was_visible =
                    with_runtime(|rt| rt.overlays.get(&id).map(|w| w.visible).unwrap_or(false));
                if alpha == 0 {
                    // Яркость 100%: оверлей не нужен. Скрываем ОДНОКРАТНО — только если
                    // он был видим (переход из Sub-Zero обратно в норму).
                    if was_visible {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        with_runtime(|rt| {
                            if let Some(w) = rt.overlays.get_mut(&id) {
                                w.visible = false;
                            }
                        });
                    }
                } else {
                    // СНАЧАЛА alpha — ТОЛЬКО потом показ. На уже видимом окне при движении
                    // ползунка вызываем исключительно SetLayeredWindowAttributes (без
                    // ShowWindow / SetWindowPos / UpdateWindow / InvalidateRect) — это и
                    // убирает чёрное мерцание.
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
                    if !was_visible {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        with_runtime(|rt| {
                            if let Some(w) = rt.overlays.get_mut(&id) {
                                w.visible = true;
                            }
                        });
                    }
                }
            }
        }
        OverlayCmd::SetAlpha { id, alpha } => {
            if let Some(hwnd) = overlay_hwnd(&id) {
                let alpha = alpha.min(MAX_ALPHA);
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
                // Если задали ненулевую alpha на скрытом окне — показываем (переходный ShowWindow).
                if alpha > 0 {
                    let was_visible =
                        with_runtime(|rt| rt.overlays.get(&id).map(|w| w.visible).unwrap_or(false));
                    if !was_visible {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        with_runtime(|rt| {
                            if let Some(w) = rt.overlays.get_mut(&id) {
                                w.visible = true;
                            }
                        });
                    }
                }
            }
        }
        OverlayCmd::Show { id } => {
            if let Some(hwnd) = overlay_hwnd(&id) {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                with_runtime(|rt| {
                    if let Some(w) = rt.overlays.get_mut(&id) {
                        w.visible = true;
                    }
                });
            }
        }
        OverlayCmd::Hide { id } => {
            if let Some(hwnd) = overlay_hwnd(&id) {
                let _ = ShowWindow(hwnd, SW_HIDE);
                with_runtime(|rt| {
                    if let Some(w) = rt.overlays.get_mut(&id) {
                        w.visible = false;
                    }
                });
            }
        }
        OverlayCmd::Recompute => recompute_all(),
        OverlayCmd::Shutdown => PostQuitMessage(0),
        OverlayCmd::ResetAll => reset_overlays(),
    }
}

/// Скрыть все оверлеи и обнулить alpha (аварийный сброс: hotkey / ResetAll).
unsafe fn reset_overlays() {
    let hwnds: Vec<HWND> = with_runtime(|rt| rt.overlays.values().map(|w| w.hwnd.0).collect());
    for hwnd in hwnds {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// Создать оверлейные окна для всех мониторов (по HMONITOR -> rcMonitor + szDevice).
/// CreateWindowExW синхронно шлёт WM_CREATE в overlay_wndproc, поэтому RUNTIME-lock
/// НЕ удерживается во время создания окон; вставка в карту — одной краткой блокировкой.
unsafe fn create_overlays(hinstance: windows::Win32::Foundation::HINSTANCE) {
    let handles = super::display::enumerate_monitor_handles();
    let mut created: Vec<(MonitorId, OverlayWin)> = Vec::new();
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
            // Сразу после создания выставляем alpha 0 (окно скрыто, не затемняет).
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
            // Начальное состояние: скрыт (яркость 100%).
            let _ = ShowWindow(hwnd, SW_HIDE);
            created.push((
                id,
                OverlayWin {
                    hwnd: SyncHwnd(hwnd),
                    rect: r,
                    visible: false,
                },
            ));
        }
    }
    with_runtime(|rt| {
        for (id, win) in created {
            rt.overlays.insert(id, win);
        }
    });
}

/// Пересчитать rect всех оверлеев под текущую конфигурация дисплеев (WM_DISPLAYCHANGE).
/// SetWindowPos реентерится в wndproc (WM_WINDOWPOSCHANGING), поэтому lock не удерживаем.
unsafe fn recompute_all() {
    let handles = super::display::enumerate_monitor_handles();
    for hmonitor in handles {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, std::ptr::addr_of_mut!(mi.monitorInfo).cast()).0 == 0 {
            continue;
        }
        let device = super::wide_to_string(&mi.szDevice);
        let id = overlay_id(&device);
        let r = mi.monitorInfo.rcMonitor;
        let hwnd = with_runtime(|rt| {
            rt.overlays.get_mut(&id).map(|win| {
                win.rect = r;
                win.hwnd.0
            })
        });
        if let Some(hwnd) = hwnd {
            let _ = SetWindowPos(
                hwnd,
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
