//! Offscreen PNG-снимки Flyout и Settings для визуальной самопроверки на macOS.
//!
//! Запуск: `cargo run -p lumarust-ui --example snapshot`
//! Рендерит через `MinimalSoftwareWindow` (software renderer, без winit/DWM) и пишет
//! `/tmp/lumarust_ui_*.png`. Сравнивай с `docs/ui-mockup.html`: ни один текст/бейдж/
//! переключатель не должен быть обрезан или вылезать за карточку.

use std::cell::RefCell;
use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter};
use slint::{ModelRc, PhysicalSize, Rgb8Pixel, VecModel};

slint::include_modules!();

thread_local! {
    /// По одному независимому окну на каждый созданный компонент.
    static WINDOWS: RefCell<Vec<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(Vec::new()) };
}

struct TestPlatform;

impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        WINDOWS.with(|ws| ws.borrow_mut().push(w.clone()));
        Ok(w)
    }
}

/// Окно только что созданного компонента (последнее в стеке).
fn last_window() -> Rc<MinimalSoftwareWindow> {
    WINDOWS.with(|ws| {
        ws.borrow()
            .last()
            .cloned()
            .expect("no window adapter created")
    })
}

/// Три монитора как на реальном Windows 11: DDC/CI, встроенная WMI-панель и [SW]-оверлей.
fn sample_items() -> Vec<MonitorItem> {
    vec![
        MonitorItem {
            name: "Generic PnP Monitor".into(),
            brightness: 75.0,
            brightness_text: "75%".into(),
            is_software: false,
            type_badge: "DDC".into(),
            sub_zero: false,
            gamma_ramp: false,
            hidden: false,
            id: "ddcci|\\\\.\\DISPLAY1".into(),
        },
        MonitorItem {
            name: "Internal Panel".into(),
            brightness: 100.0,
            brightness_text: "100%".into(),
            is_software: false,
            type_badge: "WMI".into(),
            sub_zero: true,
            gamma_ramp: false,
            hidden: false,
            id: "wmi|ATT0200000_00".into(),
        },
        MonitorItem {
            name: r"\\.\DISPLAY3".into(),
            brightness: -20.0,
            brightness_text: "-20%".into(),
            is_software: true,
            type_badge: "SW".into(),
            sub_zero: true,
            gamma_ramp: false,
            hidden: false,
            id: "overlay|\\\\.\\DISPLAY3".into(),
        },
    ]
}

fn model(items: &[MonitorItem]) -> ModelRc<MonitorItem> {
    ModelRc::new(VecModel::from_slice(items))
}

/// Отрисовать окно компонента в PNG фиксированного размера.
fn render_png(path: &str, win: &Rc<MinimalSoftwareWindow>, w: u32, h: u32) {
    win.set_size(PhysicalSize::new(w, h));
    // Фон-заполнение совпадает с тёмной палитрой, чтобы прозрачные области не были белыми.
    let mut buffer = vec![
        Rgb8Pixel {
            r: 0x20,
            g: 0x20,
            b: 0x20
        };
        (w * h) as usize
    ];
    let drew = win.draw_if_needed(|renderer| {
        renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
        // pixel_stride = ширина строки в пикселях (без поворота).
        renderer.render(&mut buffer, w as usize);
    });
    if !drew {
        eprintln!("warning: draw_if_needed reported no redraw for {path}");
    }
    let mut rgba = Vec::with_capacity((w * h) as usize * 4);
    for p in &buffer {
        rgba.push(p.r);
        rgba.push(p.g);
        rgba.push(p.b);
        rgba.push(255);
    }
    let img = image::RgbaImage::from_raw(w, h, rgba).expect("image dims mismatch");
    img.save(path)
        .unwrap_or_else(|e| panic!("save {path}: {e}"));
    println!("wrote {path} ({}x{}, drew={drew})", w, h);
}

fn main() {
    slint::platform::set_platform(Box::new(TestPlatform)).expect("set_platform once");
    let items = sample_items();

    // === Flyout, тёмная тема, Sub-Zero активен (один монитор -20%) ===
    let flyout = Flyout::new().expect("flyout new");
    flyout.set_theme(0);
    flyout.set_mica(false);
    flyout.set_monitor_model(model(&items));
    flyout.set_any_night(true);
    flyout.set_linked(false);
    // Высота по формуле flyout_logical_height для 3 мониторов (56+76+76=208 строк):
    // header 36 + window pad 16 + window spacing 12 + divider 1 + list pad 12
    // + rows 208 + row spacing 16 + footer 44 = 345. Точная подгонка без пустоты.
    flyout.set_flyout_height(345.0);
    render_png("/tmp/lumarust_ui_flyout_dark.png", &last_window(), 360, 345);
    // Диагностика: один монитор на 380px — отделить вертикальное переполнение от горизонтального.
    let one = vec![items[0].clone()];
    let f1 = Flyout::new().expect("flyout one new");
    f1.set_theme(0);
    f1.set_mica(false);
    f1.set_monitor_model(model(&one));
    f1.set_any_night(false);
    render_png("/tmp/lumarust_ui_flyout_one.png", &last_window(), 360, 380);

    // 3 монитора, все без Sub-Zero (обычные ползунки) — проверить, винит ли шкала Sub-Zero.
    let mut plain3 = items.clone();
    for it in plain3.iter_mut() {
        it.sub_zero = false;
    }
    let f3p = Flyout::new().expect("flyout plain3 new");
    f3p.set_theme(0);
    f3p.set_mica(false);
    f3p.set_monitor_model(model(&plain3));
    f3p.set_any_night(false);
    render_png(
        "/tmp/lumarust_ui_flyout_plain3.png",
        &last_window(),
        360,
        380,
    );

    // 2 монитора (один Sub-Zero) — порог по количеству.
    let two = vec![items[0].clone(), items[1].clone()];
    let f2 = Flyout::new().expect("flyout two new");
    f2.set_theme(0);
    f2.set_mica(false);
    f2.set_monitor_model(model(&two));
    f2.set_any_night(true);
    render_png("/tmp/lumarust_ui_flyout_two.png", &last_window(), 360, 380);

    // === Flyout, светлая тема ===
    let flyout_light = Flyout::new().expect("flyout light new");
    flyout_light.set_theme(1);
    flyout_light.set_mica(false);
    flyout_light.set_monitor_model(model(&items));
    flyout_light.set_any_night(true);
    render_png(
        "/tmp/lumarust_ui_flyout_light.png",
        &last_window(),
        360,
        380,
    );

    // === Settings → General ===
    let settings = Settings::new().expect("settings new");
    settings.set_theme(0);
    settings.set_mica(false);
    settings.set_tab(0);
    settings.set_monitor_model(model(&items));
    settings.set_autostart(true);
    settings.set_link_default(false);
    render_png(
        "/tmp/lumarust_ui_settings_general.png",
        &last_window(),
        520,
        420,
    );

    // === Settings → Monitors ===
    let settings_mon = Settings::new().expect("settings mon new");
    settings_mon.set_theme(0);
    settings_mon.set_mica(false);
    settings_mon.set_tab(1);
    settings_mon.set_monitor_model(model(&items));
    render_png(
        "/tmp/lumarust_ui_settings_monitors.png",
        &last_window(),
        520,
        420,
    );

    // === Settings → Hotkeys ===
    let settings_hk = Settings::new().expect("settings hk new");
    settings_hk.set_theme(0);
    settings_hk.set_mica(false);
    settings_hk.set_tab(2);
    settings_hk.set_monitor_model(model(&items));
    render_png(
        "/tmp/lumarust_ui_settings_hotkeys.png",
        &last_window(),
        520,
        420,
    );

    println!("all snapshots written to /tmp/lumarust_ui_*.png");
}
