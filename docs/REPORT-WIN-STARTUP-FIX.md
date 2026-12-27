# Отчёт: фикс зависания `lumarust.exe` при старте на Windows 11

## Симптом на реальном железе

- Двойной клик / запуск `lumarust.exe` → процесс висит (~2.1 MB в памяти), нет
  иконки в трее, нет Flyout, нет Named Pipe.
- `.\lumarust.exe --list` (GUI-subsystem) не печатает ничего; с перенаправлением
  stderr — `Error: Не удается найти указанный файл. (os error 2)`.
- `Get-ChildItem \\.\pipe\ | Where-Object { $_ -match "luma" }` — пусто: pipe не
  создан вовсе.

## Корень: deadlock на нереентерном `RUNTIME`-mutex (`overlay.rs`)

`run_overlay_thread` вызывал `create_overlays(&mut runtime(), hinstance)`, **удерживая**
глобальный `RUNTIME: Mutex<Runtime>` lock. Внутри `create_overlays` каждый
`CreateWindowExW` **синхронно** доставляет `WM_CREATE` в `overlay_wndproc`, который
ре-локает тот же `RUNTIME`-mutex на том же потоке → вечный блок (parking_lot
не реентерентен; `parking_lot` не прямая зависимость `monitor-core`, поэтому
решение — lock-scope дисциплина, а не смена примитива).

Главный поток в это время висел в `OverlayManager::new()` на `hwnd_rx.recv()`
(ожидание инициализации потока оверлеев, которое никогда не приходило). Этот вызов
происходит в `WindowsBackend::new()` → `select_backend` → **до** `rt.spawn(ipc::run_server)`.
Поэтому Named Pipe не создавался, трей и Slint-окна не инициализировались — процесс
оставался висеть с минимальным RSS. CLI получал `os error 2`, потому что pipe
`\\.\pipe\lumarust` физически не существовал.

### Исключённые подозреваемые

- `GammaBackend::new()` (`enumerate_monitor_handles` + `create_gamma_state`) — быстрый.
- `BrightnessWorker::new()` — тривиальный.
- `WindowsBackend::list_monitors()` — через `task::spawn_blocking`, не блокирует runtime.

## Что исправлено

### `overlay.rs` — lock-scope дисциплина

- Хелперы `with_runtime(|rt| ...)` (короткий lock) и `overlay_hwnd(&id) -> Option<HWND>`:
  `RUNTIME`-lock **не удерживается** через реентернтные Win32-вызовы
  (`CreateWindowExW`, `ShowWindow`, `SetWindowPos`, `SetLayeredWindowAttributes`).
- `overlay_wndproc` больше не держит lock: `WM_APP_CMD → drain_commands()`,
  `WM_DISPLAYCHANGE | WM_POWERBROADCAST → recompute_all()`,
  `WM_HOTKEY (wparam == HOTKEY_ID) → reset_overlays()`, `WM_ENDSESSION → PostQuitMessage(0)`.
- `create_overlays(hinstance)` / `recompute_all()` / `reset_overlays()` /
  `apply_command(cmd)` переписаны: создание окон накапливается в локальный
  `Vec<(MonitorId, OverlayWin)>` и вставляется **одной** краткой блокировкой;
  `SetWindowPos`/`ShowWindow` — вне lock.
- `OverlayManager::new()`: блокирующий `recv()` → `recv_timeout(3s)` +
  `tracing::warn!("overlay thread did not initialise within 3s; overlays disabled")`.
  Зависший поток оверлеев теперь деградирует в «overlays disabled», а не в вечный hang.

### `main.rs` — обязательная диагностика старта

- `init_logging()` настраивает `tracing` на запись в
  `%LOCALAPPDATA%\LumaRust\lumarust.log` (+ stderr, `with_ansi(false)`), вызывается
  **в самом начале `main()`**, до парсинга аргументов и до всякой инициализации.
- Panic-hook (`install_panic_hook` + hook в `run_gui` с `reset_software`) пишет
  payload + backtrace (`std::backtrace::Backtrace::capture()`) в тот же лог-файл.
- Логгируемые стадии: `main start → args parsed → config loaded → backend init →
  ipc pipe bound (<name>) → slint windows created → tray created → entering event loop`.
  Ошибки pipe/tray/Slint — уровень ERROR/WARN, не глотаются через `let _ = ...`.
- **CLI**: `AttachConsole(ATTACH_PARENT_PROCESS)` + переоткрытие `CONOUT$` через
  `CreateFileW`/`SetStdHandle(STD_OUTPUT_HANDLE/STD_ERROR_HANDLE)` — чтобы
  `println!`/`eprintln!` GUI-subsystem-режима печатались в PowerShell/cmd, а не в никуда.
- **CLI-фолбэк**: если демон недостижим (pipe `os error 2`) — на Windows прямой опрос
  `WindowsBackend` без демона (`--list/--get/--set/--offset/--vcp/--panel/--reset-software`),
  `Request::Panel` находит первый WMI-монитор и вызывает `set_brightness` (как daemon IPC).
  На не-Windows — понятная ошибка с именем недоступного сокета.
- **GUI**: Flyout сразу показывается у панели задач при старте (`flyout_position_near_taskbar`
  + `win.show()`) для визуальной проверки UI; tray-`JoinHandle` забинчен (`_tray_handle`)
  и жив до конца программы.

### `tray.rs` — кастомная иконка

32×32 иконка (янтарный радиальный градиент, alpha-премиль) создаётся через
`CreateIconIndirect` + `CreateDIBSection` (32-bit BGRA top-down) вместо
`IDI_APPLICATION`; при сбое — фолбэк на стандартную.

### `ui/Cargo.toml`

Добавлены фичи `windows`: `Win32_System_Console`, `Win32_Storage_FileSystem`
(для `AttachConsole`/`SetStdHandle`/`CreateFileW`).

## IPC: один общий константа-имя pipe (уже было корректно)

`crates/daemon/src/ipc.rs`: `pub const PIPE_NAME: &str = r"\\.\pipe\lumarust";` —
единственный источник имени. GUI (`run_server` → `ServerOptions::create(PIPE_NAME)`)
и CLI (`request` → `connect_and_send` → `ClientOptions::open(PIPE_NAME)`) используют
одну и ту же константу; pipe логируется с именем (`pipe = PIPE_NAME`).

## CI / дистрибуция

- `.github/workflows/ci.yml` job `windows` собирает `cargo build --release -p lumarust-ui`
  и артефакт `lumarust-windows-x86_64` из `target/release/lumarust.exe` — это **single**
  GUI+Tray+Daemon+CLI бинарь, не «голый клиент» к несуществующему `lumarust-daemon.exe`.
- Release `v0.1.0` пересобран из исправленного кода и артефакт `lumarust.exe`
  (19,672,064 байт, PE32+ GUI) обновлён через `gh release upload --clobber`.

## Верификация

- `cargo xwin check --target x86_64-pc-windows-msvc` — все 4 крейта, чисто.
- `cargo test --workspace` — 18 passed (6 daemon + 12 monitor-core), 0 failed.
- `cargo fmt --all -- --check` — чисто.
- `rg '[\p{Han}]' crates/` — пусто (нет CJK-артефактов).
- macOS GUI smoke: лог-файл содержит полную последовательность стадий
  (`logging initialised → main start → args parsed → config loaded → backend →
  ipc listening → slint windows created → entering event loop`), паник нет,
  процесс жив 5+ секунд.

## Осталось проверить на реальном Windows-железе

DWM-backdrop (Mica/Acrylic), трей-иконка, глобальные hotkey'ы, autostart-реестр,
реальный DDC/CI на подключённых мониторах, позиционирование Flyout у панели задач
с учётом DPI и несколько мониторов.