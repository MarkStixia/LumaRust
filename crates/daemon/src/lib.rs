//! LumaRust daemon: владелец бэкенда мониторов, IPC-сервер и конфиг.
//!
//! Daemon — единственный процесс, который держит [`MonitorBackend`] и обслуживает
//! клиентов (CLI, будущий Slint-flyout) через IPC. На Windows бэкенд реальный
//! (`WindowsBackend`: DDC/CI + WMI + SDR white level), на macOS/Linux —
//! [`MockBackend`](monitor_core::mock::MockBackend) для локальной разработки.

pub mod config;
pub mod ipc;
pub mod protocol;
