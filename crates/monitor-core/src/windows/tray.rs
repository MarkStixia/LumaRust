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
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    LoadIconW, PostQuitMessage, RegisterClassExW, TranslateMessage, IDI_APPLICATION, MSG, WM_APP,
    WM_COMMAND, WM_ENDSESSION, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW, WNDCLASS_STYLES,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

const CLASS_NAME: &str = "LumaRustTray";
/// Сообщение-колбэк иконки трея (uCallbackMessage).
const TRAY_CALLBACK: u32 = WM_APP + 3;
/// Id иконки трея.
const TRAY_ID: u32 = 1;

// Id пунктов контекстного меню.
const MENU_TOGGLE: usize = 1;
const MENU_SETTINGS: usize = 2;
const MENU_RESCAN: usize = 3;
const MENU_EXIT: usize = 4;

struct Ctx {
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    /// Клик по иконке трея: показать/скрыть flyout.
    on_toggle: Arc<dyn Fn() + Send + Sync>,
    /// Пункт меню Settings: открыть окно настроек.
    on_settings: Arc<dyn Fn() + Send + Sync>,
    /// Пункт меню Rescan: пересканировать мониторы + обновить UI.
    on_rescan: Arc<dyn Fn() + Send + Sync>,
    /// Яркость изменилась вне UI (hotkey/меню) — обновить flyout.
    on_change: Arc<dyn Fn() + Send + Sync>,
    /// Пункт меню Exit: завершить приложение целиком.
    on_exit: Arc<dyn Fn() + Send + Sync>,
    /// ПКМ по иконке трея: показать Slint-меню у курсора (physical px).
    on_context_menu: Arc<dyn Fn(i32, i32) + Send + Sync>,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = RefCell::new(None);
}

/// Запустить поток tray-иконки. Возвращает `JoinHandle` (None при сбое spawn).
pub fn spawn(
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    on_toggle: Arc<dyn Fn() + Send + Sync>,
    on_settings: Arc<dyn Fn() + Send + Sync>,
    on_rescan: Arc<dyn Fn() + Send + Sync>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_exit: Arc<dyn Fn() + Send + Sync>,
    on_context_menu: Arc<dyn Fn(i32, i32) + Send + Sync>,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("lumarust-tray".to_owned())
        .spawn(move || {
            // SAFETY: весь Win32-код трея изолирован здесь, на выделенном потоке.
            unsafe {
                run_tray_thread(
                    backend,
                    handle,
                    on_toggle,
                    on_settings,
                    on_rescan,
                    on_change,
                    on_exit,
                    on_context_menu,
                );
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

/// Тема таскбара: `SystemUsesLightTheme` (0 = тёмный таскбар, 1 = светлый).
/// По умолчанию dark (false), если реестр недоступен.
unsafe fn taskbar_is_light() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_VALUE_TYPE,
    };
    const PERSONALIZE_KEY: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
    let wide: Vec<u16> = PERSONALIZE_KEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key = HKEY::default();
    let err = RegOpenKeyExW(
        HKEY_CURRENT_USER,
        PCWSTR(wide.as_ptr()),
        None,
        KEY_READ,
        &mut key,
    );
    if err.0 != 0 {
        return false;
    }
    let name: Vec<u16> = "SystemUsesLightTheme"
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
    err.0 == 0 && val == 1
}

/// Плоская иконка-солнце (Twinkle Tray style): полая окружность (кольцо) + 8
/// лучей. 4× supersampling для гладких краёв. Цвет — контраст таскбару:
/// тёмный таскбар -> белый (#FFFFFF), светлый -> тёмный (#1B1B1B).
/// CreateIconIndirect + CreateDIBSection; при сбое — фолбэк на IDI_APPLICATION.
/// Публичная: используется и для WM_SETICON окна Settings (заголовок/alt-tab).
pub unsafe fn create_app_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, RGBQUAD,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};
    const SIZE: i32 = 32;
    const SS: i32 = 4; // supersampling

    // Цвет иконки по теме таскбара (premultiplied BGRA ниже).
    let light = taskbar_is_light();
    let (cr, cg, cb) = if light {
        (0x1B, 0x1B, 0x1B)
    } else {
        (0xFF, 0xFF, 0xFF)
    };

    // Геометрия солнца в 32-пространстве (центр 16,16).
    let c = 16.0f32;
    let ring_inner = 5.5f32; // полая окружность: внутренний радиус
    let ring_outer = 7.5f32; // внешний радиус (толщина кольца = 2)
    let ray_inner = 9.0f32; // луч: начало сегмента
    let ray_outer = 13.5f32; // луч: конец сегмента
    let ray_half = 1.0f32; // полуширина луча
    let angles = [0.0f32, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];

    // 32-bit BGRA, top-down (biHeight < 0), alpha-premultiplied.
    let mut pixels = vec![0u8; (SIZE as usize) * (SIZE as usize) * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut coverage = 0u32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let px = x as f32 + (sx as f32 + 0.5) / SS as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SS as f32;
                    let dx = px - c;
                    let dy = py - c;
                    let dist = (dx * dx + dy * dy).sqrt();
                    // Полая окружность (кольцо).
                    let mut inside = dist >= ring_inner && dist <= ring_outer;
                    if !inside {
                        // 8 лучей: проекция вдоль направления + перпендикулярная дистанция.
                        for &a in &angles {
                            let rad = a.to_radians();
                            let (cos, sin) = (rad.cos(), rad.sin());
                            let proj = dx * cos + dy * sin;
                            let perp = (-dx * sin + dy * cos).abs();
                            if proj >= ray_inner && proj <= ray_outer && perp <= ray_half {
                                inside = true;
                                break;
                            }
                        }
                    }
                    if inside {
                        coverage += 1;
                    }
                }
            }
            let alpha = coverage * 255 / (SS * SS) as u32;
            let a = alpha as f32 / 255.0;
            let idx = ((y * SIZE + x) * 4) as usize;
            pixels[idx] = (cb as f32 * a) as u8; // B (premultiplied)
            pixels[idx + 1] = (cg as f32 * a) as u8; // G
            pixels[idx + 2] = (cr as f32 * a) as u8; // R
            pixels[idx + 3] = alpha as u8;
        }
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0, // BI_RGB
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD::default(); 1],
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let hbm_color = match CreateDIBSection(
        None,
        std::ptr::addr_of!(bmi),
        DIB_RGB_COLORS,
        std::ptr::addr_of_mut!(bits),
        None,
        0,
    ) {
        Ok(h) => h,
        Err(_) => return LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
    };
    if !bits.is_null() {
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
    }
    // 1-bit mask (all zero = opaque); для 32-bit иконок с alpha практически игнорируется.
    let hbm_mask = CreateBitmap(SIZE, SIZE, 1, 1, None);
    let ii = ICONINFO {
        fIcon: windows::core::BOOL::from(true),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: hbm_mask,
        hbmColor: hbm_color,
    };
    match CreateIconIndirect(std::ptr::addr_of!(ii)) {
        Ok(icon) => icon,
        Err(_) => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
    }
}

/// Главный цикл потока: класс, скрытое окно, иконка трея, message loop.
unsafe fn run_tray_thread(
    backend: Arc<dyn MonitorBackend>,
    handle: Handle,
    on_toggle: Arc<dyn Fn() + Send + Sync>,
    on_settings: Arc<dyn Fn() + Send + Sync>,
    on_rescan: Arc<dyn Fn() + Send + Sync>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_exit: Arc<dyn Fn() + Send + Sync>,
    on_context_menu: Arc<dyn Fn(i32, i32) + Send + Sync>,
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
            on_settings,
            on_rescan,
            on_change,
            on_exit,
            on_context_menu,
        })
    });

    // Иконка в трее: кастомная янтарная, tooltip "LumaRust", колбэк на WM_APP+3.
    let icon = create_app_icon();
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
            // Только ЛКМ + отпускание: дабл-клик и нажатие ЛКМ игнорируем.
            if event == WM_LBUTTONUP {
                tracing::info!("tray_click: left button up -> toggle flyout");
                CTX.with(|cell| {
                    if let Some(c) = cell.borrow().as_ref() {
                        (c.on_toggle)();
                    }
                });
            } else if event == WM_RBUTTONUP {
                tracing::info!("tray_click: right button up -> show Slint context menu");
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                CTX.with(|cell| {
                    if let Some(c) = cell.borrow().as_ref() {
                        (c.on_context_menu)(pt.x, pt.y);
                    }
                });
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = wparam.0 as usize & 0xFFFF;
            CTX.with(|cell| {
                if let Some(c) = cell.borrow().as_ref() {
                    let backend = c.backend.clone();
                    let handle = c.handle.clone();
                    match id {
                        MENU_TOGGLE => {
                            tracing::info!("menu_click: Toggle Flyout");
                            (c.on_toggle)();
                        }
                        MENU_SETTINGS => {
                            tracing::info!("menu_click: Settings");
                            (c.on_settings)();
                        }
                        MENU_RESCAN => {
                            tracing::info!("menu_click: Rescan");
                            let count = handle.block_on(async move {
                                backend.list_monitors().await.map(|m| m.len()).unwrap_or(0)
                            });
                            tracing::info!(count, "tray rescan: monitors found");
                            (c.on_rescan)();
                            (c.on_change)();
                        }
                        MENU_EXIT => {
                            tracing::info!("menu_click: Quit");
                            backend.reset_software();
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
