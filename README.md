# LumaRust

Нативный аналог [Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) на Rust:
управление яркостью внешних (DDC/CI) и встроенных (WMI) мониторов Windows 10/11 из
системного трея.

## Архитектура

Cargo workspace:

- `crates/monitor-core` — кроссплатформенное ядро: модели мониторов, трейт `MonitorBackend`,
  `MockBackend` (тесты и локальный запуск на macOS), `WindowsBackend` (DDC/CI + WMI +
  HDR SDR white level), worker-очередь яркости с coalescing/debounce и ретраями.
- `crates/daemon` — конфиг (`%APPDATA%`), IPC (Named Pipes на Windows / Unix socket на macOS),
  системные события, трей, хоткеи.
- `crates/cli` — standalone CLI-клиент (исторически; дублируется флагами `lumarust`).
- `crates/ui` — **единая точка входа**, бинарь `lumarust` (`lumarust.exe` на Windows):
  без аргументов — трей + daemon (IPC-сервер, воркер яркости, глобальные хоткеи) +
  скрытый Slint-flyout у трея (ползунки, темы, Mica/Acrylic, DPI-позиционирование);
  с флагами/субкомандами (`--list`, `--get`, `--set`, `--offset`, `--vcp`, `--panel`,
  `--reset-software`, `--ping`, `--mock`) — консольный режим через IPC без UI.

## Сборка

Разработка на macOS, целевая платформа — Windows (`x86_64-pc-windows-msvc`):

```bash
# нативные тесты (MockBackend)
cargo test

# кросс-проверка всего Windows-кода
cargo xwin check --target x86_64-pc-windows-msvc

# релизный lumarust.exe (кросс-компиляция с macOS)
cargo xwin build --release --target x86_64-pc-windows-msvc -p lumarust-ui
# → target/x86_64-pc-windows-msvc/release/lumarust.exe
```

## CI

GitHub Actions ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)):
- `check` (ubuntu): `cargo fmt --check` + `cargo build --workspace` + `cargo test --workspace`;
- `windows` (windows-latest): релизная сборка `lumarust.exe` + тесты + upload артефакта.

## Лицензия

MIT. Оригинальная идея и UI-концепция — [xanderfrangos/twinkle-tray](https://github.com/xanderfrangos/twinkle-tray).