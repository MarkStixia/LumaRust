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
- `crates/cli` — CLI, совместимый по флагам с Twinkle Tray (`--list`, `--set`, `--offset`,
  `--vcp`, `--panel`, ...).
- `crates/ui` — flyout-окно у трея на Slint: ползунки яркости, темы, DPI-позиционирование.

## Сборка

Разработка на macOS, целевая платформа — Windows (`x86_64-pc-windows-msvc`):

```bash
# нативные тесты (MockBackend)
cargo test

# кросс-проверка всего Windows-кода
cargo xwin check --target x86_64-pc-windows-msvc
```

## Лицензия

MIT. Оригинальная идея и UI-концепция — [xanderfrangos/twinkle-tray](https://github.com/xanderfrangos/twinkle-tray).