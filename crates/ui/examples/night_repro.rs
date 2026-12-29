//! Минимальная репро паники «RefCell already borrowed» при клике «Ночь / Sub-Zero».
//! Диспатчит синтетический клик по пилюле (полный путь реального клика:
//! dispatch_event -> process_mouse_input -> item_rc.borrow() удерживается через
//! колбэк night-toggled -> refresh() -> set_vec).
use slint::{ModelRc, VecModel};
use std::rc::Rc;

slint::include_modules!();

fn main() {
    let flyout = Flyout::new().expect("Flyout::new");

    let items = vec![
        MonitorItem {
            name: "AQ32H3".into(),
            brightness: 72.0,
            brightness_text: "72%".into(),
            is_software: false,
            type_badge: "DDC".into(),
            sub_zero: true,
            gamma_ramp: false,
            hidden: false,
            id: "ddcci|DISPLAY1".into(),
        },
        MonitorItem {
            name: "DP".into(),
            brightness: 22.0,
            brightness_text: "22%".into(),
            is_software: false,
            type_badge: "DDC".into(),
            sub_zero: false,
            gamma_ramp: false,
            hidden: false,
            id: "ddcci|DISPLAY2".into(),
        },
        MonitorItem {
            name: "JRP7006H".into(),
            brightness: 100.0,
            brightness_text: "100%".into(),
            is_software: true,
            type_badge: "SW".into(),
            sub_zero: false,
            gamma_ramp: false,
            hidden: false,
            id: "overlay|DISPLAY3".into(),
        },
    ];

    let model = Rc::new(VecModel::from(items.clone()));
    flyout.set_monitor_model(ModelRc::from(model.clone()));
    flyout.set_flyout_height(360.0);

    // refresh() как в main.rs: set_vec + set_flyout_height — синхронно внутри колбэка.
    let model2 = model.clone();
    let flyout_weak = flyout.as_weak();
    let refresh = move || {
        let all: Vec<MonitorItem> = items.clone();
        model2.set_vec(all.clone());
        let _visible: Vec<MonitorItem> = all.iter().filter(|i| !i.hidden).cloned().collect();
        if let Some(f) = flyout_weak.upgrade() {
            f.set_flyout_height(360.0);
        }
    };

    // night-toggled handler как в main.rs (синхронный refresh внутри колбэка).
    let refresh_night = refresh;
    let flyout_night = flyout.as_weak();
    flyout.on_night_toggled(move || {
        let night = flyout_night
            .upgrade()
            .map(|f| f.get_night_active())
            .unwrap_or(false);
        refresh_night();
        if let Some(f) = flyout_night.upgrade() {
            f.set_any_night(night);
            f.set_reset_enabled(night);
        }
        eprintln!("night toggled: {night}");
    });

    flyout.show().expect("show");

    // Синтетический клик по пилюле «Ночь» — полный dispatch-путь реального клика.
    let pos = slint::LogicalPosition::new(90.0, 360.0 - 26.0);
    let win = flyout.window();
    win.dispatch_event(slint::platform::WindowEvent::PointerPressed {
        position: pos,
        button: slint::platform::PointerEventButton::Left,
    });
    win.dispatch_event(slint::platform::WindowEvent::PointerReleased {
        position: pos,
        button: slint::platform::PointerEventButton::Left,
    });
    eprintln!("click dispatched");

    slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
        let _ = slint::quit_event_loop();
    });

    slint::run_event_loop().expect("run_event_loop");
}
