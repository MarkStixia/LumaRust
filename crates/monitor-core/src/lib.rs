//! `monitor-core` — ядро обнаружения мониторов и управления яркостью.
//!
//! Крейт кроссплатформенный: на macOS и в тестах работает [`MockBackend`],
//! на Windows (`#[cfg(target_os = "windows")]`) — реальный backend поверх
//! DDC/CI (`dxva2`), WMI `root\wmi` и HDR SDR white level.
//!
//! DDC/CI никогда не вызывается синхронно из UI-потока: запись яркости идёт
//! через [`BrightnessWorker`](crate::worker::BrightnessWorker) с coalescing/debounce
//! и ретраями транзиентных I²C-ошибок.

pub mod backend;
pub mod mock;
pub mod models;
pub mod subzero;
pub mod worker;

#[cfg(target_os = "windows")]
pub mod windows;

pub use backend::{BackendError, MonitorBackend};
pub use models::{BrightnessRange, ConnectionType, MonitorId, MonitorInfo};
pub use subzero::{sub_zero_mapping, SubZeroState};

#[cfg(target_os = "windows")]
pub use windows::{diagnose_report, WindowsBackend};
