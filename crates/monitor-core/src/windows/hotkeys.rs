//! Глобальные hotkey'ы LumaRust: яркость +/- и аварийный сброс.
//!
//! Отдельный Win32-поток с message loop; hotkey'ы зарегистрированы через
//! `RegisterHotKey` на скрытом окне этого же потока (`WM_HOTKEY` приходит в его
//! message loop). Действия выполняются через `tokio::runtime::Handle::block_on`,
//! чтобы не блокировать async-рантайм daemon'а.

use std::cell::RefCell;
use std::sync::mpsc;
use std::sync::Arc;

use crate::MonitorBackend;
use tokio::runtime::Handle;

use windows::core::BSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    VK_DOWN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, TranslateMessage, MSG, WM_APP, WM_ENDSESSION, WM_HOTKEY,
    WNDCLASSEXW, WNDCLASS_STYLES, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

/// Id зарегистрированных hotkey'ов.
const HK_INCREASE: i32 = 10;
const HK_DECREASE: i32 = 11;
const HK_RESET: i32 = 12;

const CLASS_NAME: &str = "LumaRustHotkey";
/// Сообщение-пробуждение для перерегистрации hotkey'ов (изменён конфиг).
const MSG_RECONFIG: u32 = WM_APP + 2;

/// Команда перерегистрации: разобранные (модификаторы, vk) для трёх действий.
struct Reconfig {
    inc: (HOT_KEY_MODIFIERS, u32),
    dec: (HOT_KEY_MODIFIERS, u32),
    rst: (HOT_KEY_MODIFIERS, u32),
}

/// Контекст wndproc: бэкенд + tokio-handle + on_change, доступны из message loop потока.
struct Ctx {
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    on_change: Arc<dyn Fn() + Send + Sync>,
    current: Reconfig,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = RefCell::new(None);
}

/// Контроллер hotkey'ов: живая перерегистрация при смене комбинаций в Settings.
pub struct HotkeyController {
    tx: mpsc::Sender<Reconfig>,
    /// HWND как usize (сырой указатель не Send/Sync), чтобы шарить между потоками.
    hwnd: Arc<std::sync::Mutex<Option<usize>>>,
}

impl HotkeyController {
    /// Перерегистрировать hotkey'ы с новыми комбинациями (строки вида "Ctrl+Alt+Up").
    pub fn reconfigure(&self, increase: &str, decrease: &str, reset: &str) {
        let inc = parse_hotkey(increase).unwrap_or((MOD_CONTROL | MOD_ALT, VK_UP.0 as u32));
        let dec = parse_hotkey(decrease).unwrap_or((MOD_CONTROL | MOD_ALT, VK_DOWN.0 as u32));
        let rst = parse_hotkey(reset).unwrap_or((MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x30));
        if self.tx.send(Reconfig { inc, dec, rst }).is_err() {
            return;
        }
        // Пробудить message loop потока hotkey'ов.
        if let Ok(guard) = self.hwnd.lock() {
            if let Some(val) = guard.as_ref().copied() {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(val as *mut std::ffi::c_void)),
                        MSG_RECONFIG,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }
}

/// Запустить поток глобальных hotkey'ов. Возвращает `(JoinHandle, HotkeyController)`.
pub fn spawn(
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    increase: &str,
    decrease: &str,
    reset: &str,
    on_change: Arc<dyn Fn() + Send + Sync>,
) -> (Option<std::thread::JoinHandle<()>>, HotkeyController) {
    let inc = parse_hotkey(increase).unwrap_or((MOD_CONTROL | MOD_ALT, VK_UP.0 as u32));
    let dec = parse_hotkey(decrease).unwrap_or((MOD_CONTROL | MOD_ALT, VK_DOWN.0 as u32));
    let rst = parse_hotkey(reset).unwrap_or((MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x30));

    let (tx, rx) = mpsc::channel::<Reconfig>();
    let hwnd_slot: Arc<std::sync::Mutex<Option<usize>>> = Arc::new(std::sync::Mutex::new(None));
    let controller = HotkeyController {
        tx,
        hwnd: hwnd_slot.clone(),
    };

    let join = std::thread::Builder::new()
        .name("lumarust-hotkeys".to_owned())
        .spawn(move || {
            // SAFETY: весь Win32-код hotkey'ов изолирован здесь, на выделенном потоке.
            unsafe {
                run_hotkey_thread(backend, handle, on_change, rx, hwnd_slot, inc, dec, rst);
            }
        })
        .ok();
    (join, controller)
}

/// Разобрать строку вида `"Ctrl+Alt+Shift+0"` в `(модификаторы, vk)`.
fn parse_hotkey(s: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut vk: Option<u32> = None;
    for part in s.split('+') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "meta" | "super" => mods |= MOD_WIN,
            key => vk = Some(parse_vk(key)?),
        }
    }
    Some((mods, vk?))
}

/// Виртуальный код клавиши из имени (буква/цифра/стрелка).
fn parse_vk(key: &str) -> Option<u32> {
    let k = key.to_ascii_uppercase();
    if k.chars().count() == 1 {
        let c = k.chars().next()?;
        if c.is_ascii_alphanumeric() {
            return Some(c as u32);
        }
    }
    match k.as_str() {
        "UP" => Some(VK_UP.0 as u32),
        "DOWN" => Some(VK_DOWN.0 as u32),
        "LEFT" => Some(0x25),
        "RIGHT" => Some(0x27),
        _ => None,
    }
}

/// Главный цикл потока: класс, скрытое окно, регистрация hotkey'ов, message loop.
unsafe fn run_hotkey_thread(
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    on_change: Arc<dyn Fn() + Send + Sync>,
    rx: mpsc::Receiver<Reconfig>,
    hwnd_slot: Arc<std::sync::Mutex<Option<usize>>>,
    inc: (HOT_KEY_MODIFIERS, u32),
    dec: (HOT_KEY_MODIFIERS, u32),
    rst: (HOT_KEY_MODIFIERS, u32),
) {
    let class_name = BSTR::from(CLASS_NAME);
    let hinstance = GetModuleHandleW(None)
        .map(|h| HINSTANCE(h.0))
        .unwrap_or_default();

    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(hotkey_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: Default::default(),
        hCursor: Default::default(),
        hbrBackground: Default::default(),
        lpszMenuName: windows::core::PCWSTR::null(),
        lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
        hIconSm: Default::default(),
    };
    RegisterClassExW(&class);

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        &class_name,
        &BSTR::from("LumaRustHotkeys"),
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

    let _ = RegisterHotKey(Some(hwnd), HK_INCREASE, inc.0, inc.1);
    let _ = RegisterHotKey(Some(hwnd), HK_DECREASE, dec.0, dec.1);
    let _ = RegisterHotKey(Some(hwnd), HK_RESET, rst.0, rst.1);

    CTX.with(|ctx| {
        *ctx.borrow_mut() = Some(Ctx {
            backend,
            handle,
            on_change,
            current: Reconfig { inc, dec, rst },
        })
    });
    if let Ok(mut guard) = hwnd_slot.lock() {
        *guard = Some(hwnd.0 as usize);
    }

    let mut msg = MSG::default();
    loop {
        let ret = GetMessageW(&mut msg, None, 0, 0);
        if ret.0 <= 0 {
            break;
        }
        if msg.message == MSG_RECONFIG {
            // Перерегистрация: берём последнюю команду из канала.
            let mut latest = None;
            while let Ok(r) = rx.try_recv() {
                latest = Some(r);
            }
            if let Some(new) = latest {
                CTX.with(|ctx| {
                    if let Some(c) = ctx.borrow_mut().as_mut() {
                        let _ = UnregisterHotKey(Some(hwnd), HK_INCREASE);
                        let _ = UnregisterHotKey(Some(hwnd), HK_DECREASE);
                        let _ = UnregisterHotKey(Some(hwnd), HK_RESET);
                        let _ = RegisterHotKey(Some(hwnd), HK_INCREASE, new.inc.0, new.inc.1);
                        let _ = RegisterHotKey(Some(hwnd), HK_DECREASE, new.dec.0, new.dec.1);
                        let _ = RegisterHotKey(Some(hwnd), HK_RESET, new.rst.0, new.rst.1);
                        c.current = new;
                    }
                });
            }
            continue;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    let _ = UnregisterHotKey(Some(hwnd), HK_INCREASE);
    let _ = UnregisterHotKey(Some(hwnd), HK_DECREASE);
    let _ = UnregisterHotKey(Some(hwnd), HK_RESET);
    let _ = DestroyWindow(hwnd);
}

unsafe extern "system" fn hotkey_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_HOTKEY {
        let id = wparam.0 as i32;
        CTX.with(|ctx| {
            if let Some(c) = ctx.borrow().as_ref() {
                dispatch_hotkey(id, c.backend.clone(), c.handle.clone());
                (c.on_change)();
            }
        });
        return LRESULT(0);
    }
    if msg == WM_ENDSESSION {
        PostQuitMessage(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Выполнить действие по id hotkey'а (синхронно, через `block_on`).
fn dispatch_hotkey(id: i32, backend: Arc<dyn MonitorBackend>, handle: Handle) {
    match id {
        HK_INCREASE => handle.block_on(super::adjust_all(&backend, 5)),
        HK_DECREASE => handle.block_on(super::adjust_all(&backend, -5)),
        HK_RESET => {
            backend.reset_software();
            tracing::info!("emergency reset via hotkey");
        }
        _ => {}
    }
}
