# Этап 6.5 — интеграция + Windows-polish

**Коммит:** `f66350a` (ветка `main`, push в `origin/main`)

## Что сделано

### 1. Единая точка входа (`crates/ui/src/main.rs`)
- **Без аргументов:** трей + daemon (IPC-сервер `\\.\pipe\lumarust` / unix-сокет,
  `BrightnessWorker` с debounce/coalescing, глобальные hotkey'ы) + скрытый Flyout.
  Клик по иконке трея переключает Flyout (show/hide + позиционирование у таскбара).
- **С аргументами:** консольный режим через IPC, Slint не запускается.
  Флаги: `--list`, `--get <id>`, `--set <id> --value <v>`, `--offset <id> --delta <d>`,
  `--vcp <id> --code <c> [--value <v>]`, `--panel <v>`, `--reset-software`, `--ping`,
  `--mock`. Дублируются субкомандами (`list/get/set/offset/vcp-get/vcp-set/panel/reset-software/ping`).
- Бэкенд: Windows → `WindowsBackend` (DDC/CI + WMI + SDR white level + overlay/gamma);
  macOS и `--mock` → `MockBackend`.

### 2. UI ↔ daemon / реальные бэкенды
- Все изменения Settings/Flyout персистятся в `config.toml` и грузятся при старте:
  `theme`, `autostart`, `link_default`, custom monitor `name`/`hidden`/`sub_zero`,
  `gamma_ramp` (software mode), hotkeys.
- Реактивное обновление при изменении яркости из CLI/hotkey'ов:
  `ChangeNotifier` в IPC (`notifier.fire()`) → `slint::invoke_from_event_loop(refresh)`.
- DDC/CI никогда не вызывается синхронно из UI-потока — только через task queue воркера.

### 3. Windows windowing (`crates/ui/src/win_native.rs`, новый файл)
- `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`, `DWMWA_USE_IMMERSIVE_DARK_MODE`
  (обновление при смене темы), `DWMWA_SYSTEMBACKDROP_TYPE`
  (`DWMSBT_TRANSIENTWINDOW` для Flyout / `DWMSBT_MAINWINDOW` для Settings).
- При успехе backdrop'а — прозрачный фон Slint (Mica/Acrylic просвечивает);
  на Win10 при отказе — fallback на непрозрачный фон из `Palette` (`mica` prop).
- Flyout: `WS_EX_TOOLWINDOW` + `TOPMOST`, позиционирование у таскбара
  (`MonitorFromPoint` + work area, отступ 12px, DPI-aware через `scale_factor`),
  автоскрытие при потере фокуса (`WM_KILLFOCUS`/`WM_ACTIVATEAPP` через subclass wndproc),
  без выхода из приложения.
- Реальный autostart: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, значение `LumaRust`.
- Живая перерегистрация hotkey'ов: `HotkeyController` + `mpsc` + `PostMessageW(MSG_RECONFIG)`.

### 4. Mouse wheel + UI polish
- Колесо мыши над областью имени монитора (`monitor_row.slint`) и над ползунком
  (`brightness_slider.slint`): шаг ±5% за тик, диапазон Sub-Zero aware
  (`TouchArea` `scroll-event`, clamp `-50..100` при sub-zero, иначе `0..100`).
- Перехват hotkey'ов в Settings: скрытый `FocusScope` + `key-pressed`;
  Slint отдаёт raw-символ (`event.text`) и префикс модификаторов, маппинг
  стрелок (X11-коды `F700..F703`) и Escape (`\u{1b}`) — в Rust.
- Все строки UI на английском, CJK-мусор убран (`rg '[\p{Han}]'` пусто).

### 5. Daemon / monitor-core
- `ChangeNotifier` в `ipc.rs` (single subscriber slot) — оповещение UI об out-of-UI изменениях.
- Tray Exit → `on_exit` колбэк: в UI `slint::quit_event_loop()`, в standalone daemon —
  `mpsc` + `tokio::select!` alongside `run_server`/`ctrl_c`.
- `WindowsBackend` interior mutability: `Mutex<HashSet<String>>` (gamma_devices),
  `AtomicBool` (sub_zero) — переключение из Settings без `&mut self`.
- `HWND` в слоте hotkey'ов хранится как `usize` (сырой указатель не Send/Sync).

## Проверки
| Проверка | Результат |
|---|---|
| `cargo build --workspace` | ✅ |
| `cargo test --workspace` | ✅ 18 passed (6 daemon/config + 12 monitor-core) |
| `cargo fmt --all -- --check` | ✅ |
| `cargo xwin check --target x86_64-pc-windows-msvc` | ✅ (Windows-пути: win_native, tray, hotkeys, WindowsBackend) |
| `rg '[\p{Han}]' crates/` | ✅ пусто |
| e2e daemon+CLI (macOS, MockBackend) | ✅ ping/list/get/set/offset/vcp/panel/reset-software |
| GUI smoke (macOS, 4s) | ✅ жив, IPC слушает, без паник |

## Замечания / ограничения
- Dev-машина — macOS (arm64); Windows-специфичный код (DWM, tray, hotkeys, registry,
  реальный DDC/CI) верифицирован только через `cargo xwin check`, не запуском на реальном Железе.
- `--offset -10` без `<id>` падает с unclear-ошибкой clap (нужен `--offset <id> --delta -10`);
  `--delta` имеет `allow_hyphen_values`.
- Standalone `lumarust-daemon` и GUI-бинарь делят один IPC-сокет — запускать по одному.

## Далее — Этап 7
CI (GitHub Actions: build/test на macOS + кросс-compile Windows через xwin) и
сборка релизного `lumarust.exe`.