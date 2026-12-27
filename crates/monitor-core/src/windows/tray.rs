//! Tray-иконка LumaRust (Windows): `Shell_NotifyIconW` + контекстное меню.
//!
//! Отдельный Win32-поток с message loop и скрытым message-window. Иконка
//! добавляется через `Shell_NotifyIconW(NIM_ADD)`; клик/ПКМ приходят как
//! `uCallbackMessage` на hidden-окно. Меню — `CreatePopupMenu` + `AppendMenuW` +
//! `TrackPopupMenu`; выбор пункта приходит как `WM_COMMAND`.

use std::cell::RefCell;
use std::sync::Arc;

use crate::MonitorBackend;
use tokio::runtime::Handle;

use windows::core::BSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostQuitMessage, RegisterClassExW,
    TrackPopupMenu, TranslateMessage, IDI_APPLICATION, MF_STRING, MSG, TPM_BOTTOMALIGN, WM_APP,
    WM_COMMAND, WM_ENDSESSION, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW,
    WNDCLASS_STYLES, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

const CLASS_NAME: &str = "LumaRustTray";
/// Сообщение-колбэк иконки трея (uCallbackMessage).
const TRAY_CALLBACK: u32 = WM_APP + 3;
/// Id иконки трея.
const TRAY_ID: u32 = 1;

// Id пунктов контекстного меню.
const MENU_TOGGLE: usize = 1;
const MENU_BRIGHTNESS_UP: usize = 2;
const MENU_BRIGHTNESS_DOWN: usize = 3;
const MENU_RESET: usize = 4;
const MENU_EXIT: usize = 5;

struct Ctx {
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    /// Клик по иконке трея: показать/скрыть flyout.
    on_toggle: Arc<dyn Fn() + Send + Sync>,
    /// Яркость изменилась вне UI (hotkey/меню) — обновить flyout.
    on_change: Arc<dyn Fn() + Send + Sync>,
    /// Пункт меню Exit: завершить приложение целиком.
    on_exit: Arc<dyn Fn() + Send + Sync>,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = RefCell::new(None);
}

/// Запустить поток tray-иконки. Возвращает `JoinHandle` (None при сбое spawn).
pub fn spawn(
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    on_toggle: Arc<dyn Fn() + Send + Sync>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_exit: Arc<dyn Fn() + Send + Sync>,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("lumarust-tray".to_owned())
        .spawn(move || {
            // SAFETY: весь Win32-код трея изолирован здесь, на выделенном потоке.
            unsafe {
                run_tray_thread(backend, handle, on_toggle, on_change, on_exit);
            }
        })
        .ok()
}

/// Заполнить `[u16; 128]` tip-строки (UTF-16, NUL-терминированная).
fn fill_tip(dst: &mut [u16; 128], text: &str) {
    for (i, c) in text.encode_utf16().take(dst.len() - 1).enumerate() {
        dst[i] = c;
    }
    dst[text.encode_utf16().count().min(dst.len() - 1)] = 0;
}

/// Главный цикл потока: класс, скрытое окно, иконка трея, message loop.
unsafe fn run_tray_thread(
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    on_toggle: Arc<dyn Fn() + Send + Sync>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_exit: Arc<dyn Fn() + Send + Sync>,
) {
    let class_name = BSTR::from(CLASS_NAME);
    let hinstance = GetModuleHandleW(None)
        .map(|h| HINSTANCE(h.0))
        .unwrap_or_default();

    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(tray_wndproc),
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
        &BSTR::from("LumaRustTray"),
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

    CTX.with(|ctx| {
        *ctx.borrow_mut() = Some(Ctx {
            backend,
            handle,
            on_toggle,
            on_change,
            on_exit,
        })
    });

    // Иконка в трее: tooltip "LumaRust", колбэк на WM_APP+3.
    let icon = LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
    let mut nid = NOTIFYICONDATAW::default();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = TRAY_CALLBACK;
    nid.hIcon = icon;
    fill_tip(&mut nid.szTip, "LumaRust");
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);

    let mut msg = MSG::default();
    loop {
        let ret = GetMessageW(&mut msg, None, 0, 0);
        if ret.0 <= 0 {
            break;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    let _ = DestroyWindow(hwnd);
}

unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        TRAY_CALLBACK => {
            // lParam содержит событие мыши (WM_RBUTTONUP / WM_LBUTTONUP / ...).
            let event = lparam.0 as u32;
            if matches!(event, WM_LBUTTONUP | WM_LBUTTONDBLCLK) {
                // ЛКМ — показать/скрыть flyout.
                CTX.with(|cell| {
                    if let Some(c) = cell.borrow().as_ref() {
                        (c.on_toggle)();
                    }
                });
            } else if event == WM_RBUTTONUP {
                show_menu(hwnd);
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = wparam.0 as usize & 0xFFFF;
            CTX.with(|cell| {
                if let Some(c) = cell.borrow().as_ref() {
                    let backend = c.backend.clone();
                    let handle = c.handle.clone();
                    let on_change = c.on_change.clone();
                    match id {
                        MENU_TOGGLE => (c.on_toggle)(),
                        MENU_BRIGHTNESS_UP => {
                            handle.block_on(super::adjust_all(&backend, 5));
                            on_change();
                        }
                        MENU_BRIGHTNESS_DOWN => {
                            handle.block_on(super::adjust_all(&backend, -5));
                            on_change();
                        }
                        MENU_RESET => {
                            backend.reset_software();
                            on_change();
                        }
                        MENU_EXIT => {
                            (c.on_exit)();
                            PostQuitMessage(0);
                        }
                        _ => {}
                    }
                }
            });
            return LRESULT(0);
        }
        WM_ENDSESSION => PostQuitMessage(0),
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Показать контекстное меню трея у курсора.
unsafe fn show_menu(hwnd: HWND) {
    let menu = CreatePopupMenu().unwrap_or_default();
    if menu.0.is_null() {
        return;
    }
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        MENU_TOGGLE,
        &BSTR::from("Show / hide LumaRust"),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        MENU_BRIGHTNESS_UP,
        &BSTR::from("Increase brightness"),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        MENU_BRIGHTNESS_DOWN,
        &BSTR::from("Decrease brightness"),
    );
    let _ = AppendMenuW(menu, MF_STRING, MENU_RESET, &BSTR::from("Emergency reset"));
    let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, &BSTR::from("Exit"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = TrackPopupMenu(menu, TPM_BOTTOMALIGN, pt.x, pt.y, None, hwnd, None);
    let _ = DestroyMenu(menu);
}
