# REPORT — Windows 11: flyout/process lifecycle + `--list` non-empty

Один коммит, закрывающий два кластера багов с реального железа Windows 11.

## 1. Flyout window / process lifecycle

### Event loop + закрытие окон
- `slint::run_event_loop()` → **`slint::run_event_loop_until_quit()`**: цикл живёт,
  пока явно не вызван `quit_event_loop()`.
- На **обоих** окнах (`Flyout` и `Settings`) повешен `window().on_close_requested(...)`
  → `CloseRequestResponse::HideWindow` + лог `flyout/settings close requested -> hide`.
  Крестик/Esc **скрывают** окно, а не завершают процесс.
- Реальный выход — только через **Quit** в меню трея (`on_exit` → `slint::quit_event_loop()`).
- После выхода из цикла логируется причина: `event loop exited: quit requested`.

### «Чёрный квадратик в углу» — фикс размера + позиционирование
- `.slint` Flyout: жёсткие `width: 360px; height: 480px` (Slint не даёт
  `width`+`min-width` одновременно — оставлены фиксированные размеры).
- Временно **сплошной фон** `palette.surface-flyout` (убран прозрачный/Mica-path),
  `flyout.set_mica(false)` — flyout не схлопывается в чёрный 0×0 до отрисовки.
- **Первый показ — внутри event loop** через `slint::Timer::single_shot(100ms)`:
  winit успевает завершить начальную раскладку, `win.size()` (PhysicalSize) уже реальный.
- `win_native::flyout_position_near_taskbar(hwnd, phys_w, phys_h)` считает позицию в
  **физических пикселях** из `MONITORINFO::rcWork` монитора под курсором
  (`x = work.right - phys_w - 12`, `y = work.bottom - phys_h - 12`) с клампом в work area.
- `win_native::show_flyout_window(hwnd, x, y, phys_w, phys_h)` — `SetWindowPos`
  **без `SWP_NOSIZE`** (размер применяется) + `SetForegroundWindow`.
- Лог на каждый показ: `dpi`, `scale`, `work_area`, `x, y, phys_w, phys_h`.

### Toolwindow + topmost + авто-скрытие
- `make_flyout_toolwindow_topmost`: снимаем `WS_EX_APPWINDOW`, ставим
  `WS_EX_TOOLWINDOW | WS_EX_TOPMOST`; если окно показано —
  `SW_HIDE` → смена exstyle → `SetWindowPos(SWP_FRAMECHANGED)` → `SW_SHOW`.
- Subclass скрывает flyout по потере фокуса (`WM_KILLFOCUS` / `WM_ACTIVATEAPP==0`)
  с **cooldown 350 мс** (`last_hide_ms` в `SubclassCtx`) против дёрганья при показе.
- Логи: `flyout_show`, `flyout_hide`, `focus_lost` (в т.ч. `within 350ms cooldown`).

### Tray
- ЛКМ (`WM_LBUTTONUP`) → toggle flyout; ПКМ (`WM_RBUTTONUP`) → контекстное меню.
  Дабл-клик и нажатие ЛКМ игнорируются.
- Меню: **Toggle Flyout / Settings / Rescan / — / Quit** (яркость ±10% и reset убраны).
- `Rescan` делает настоящий `backend.list_monitors()` + лог `tray rescan: monitors found`
  + `on_rescan` (перестроить UI) / `on_change`.
- `Quit` → sync `backend.reset_software()` + `on_exit` + `PostQuitMessage`.
- `SetForegroundWindow(hwnd)` перед `TrackPopupMenu(TPM_BOTTOMALIGN)`.
- Логи: `tray_click`, `menu_click: <пункт>`.

## 2. `lumarust.exe --list` → непустой список мониторов

- **Изоляция ошибок бэкендов** (`windows/mod.rs`): сбой DDC/CI
  (`"DDC/CI enumerate failed; continuing with WMI/SDR/overlay"`) и WMI
  (`WBEM_E_NOT_SUPPORTED` / `RPC_E_TOO_LATE` на десктопах) — `WARN` + продолжение,
  а не `?`. `get_sdr_white_level` — `WARN` + фолбэк.
- **`EnumDisplayMonitors` — источник истины** для fallback/overlay: все активные
  `HMONITOR` + `MONITORINFOEXW::szDevice` (`\\.\DISPLAY1`) как стабильный ключ/id.
- Per-handle: `GetPhysicalMonitorsFromHMONITOR` + `GetVCPFeatureAndVCPFeatureReply(0x10)`
  с **1–2 ретраями** (~50 мс пауза); нерешённый монитор → `BackendKind::SoftwareOverlay` (`[SW]`).
- Каждый uncovered активный `HMONITOR` получает `[SW]`-запись → `list_monitors()`
  **никогда не пустой** при подключённом дисплее.
- Пустой список — явный `tracing::error!("list_monitors returned EMPTY: ...")`.
- **Первичный скан реально запускается** при старте демона и UI
  (`initial monitor scan at daemon/UI startup` + per-monitor `name/backend/brightness`).
- Подробный лог в `%LOCALAPPDATA%\LumaRust\lumarust.log`.

## Верификация
- `cargo xwin check --target x86_64-pc-windows-msvc` — чисто (4 крейта, без warnings).
- `cargo fmt --all -- --check` — чисто.
- `cargo test --workspace` — 18 passed (daemon 6 + monitor-core 12), 0 failed.
- macOS GUI smoke: `--mock` стартует, `initial monitor scan count=4`, event loop entered.

## Реальное железо (после деплоя)
Mica/Acrylic, tray-иконка, hotkeys, autostart, DDC/CI, DPI-aware Flyout,
мульти-монитор, вывод `--list` — проверить на Windows 11.