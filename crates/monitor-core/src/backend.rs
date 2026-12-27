//! Трейт бэкенда управления мониторами и типы ошибок.

use async_trait::async_trait;

use crate::models::{MonitorId, MonitorInfo};

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("monitor not found: {0}")]
    NotFound(String),

    #[error("operation not supported by monitor {0}")]
    Unsupported(String),

    /// Транзиентная ошибка I²C/DDC: монитор мог быть занят либо кабель нестабилен.
    /// Worker ретраит такие ошибки.
    #[error("transient DDC/CI error: {0}")]
    Transient(String),

    #[error("operation timed out")]
    Timeout,

    #[error("I/O error: {0}")]
    Io(String),
}

impl BackendError {
    /// Стоит ли повторять операцию (транзиентный сбой I²C, таймаут).
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Transient(_) | Self::Timeout)
    }
}

/// Платформенно-зависимый бэкенд управления мониторами.
///
/// Реализации: [`MockBackend`](crate::mock::MockBackend) (кроссплатформенный, для тестов
/// и локального запуска на macOS) и `WindowsBackend` (DDC/CI + WMI + SDR white level).
#[async_trait]
pub trait MonitorBackend: Send + Sync {
    /// Перечислить мониторы с дедупликацией встроенных экранов (WMI) и записей DDC/CI.
    async fn list_monitors(&self) -> Result<Vec<MonitorInfo>, BackendError>;

    async fn get_brightness(&self, id: &MonitorId) -> Result<u8, BackendError>;

    async fn set_brightness(&self, id: &MonitorId, value: u8) -> Result<(), BackendError>;

    /// Прочитать произвольный VCP-код (контраст 0x12, gain и т.п.).
    async fn get_vcp(&self, id: &MonitorId, code: u8) -> Result<u8, BackendError>;

    async fn set_vcp(&self, id: &MonitorId, code: u8, value: u8) -> Result<(), BackendError>;

    /// Освободить платформенные ресурсы (handles физических мониторов, WMI-перечисление).
    fn release(&self);

    /// Аварийный сброс программного затемнения: скрыть все оверлеи (alpha 0)
    /// и восстановить исходную gamma LUT всех мониторов. Вызывается по
    /// `--reset-software` / hotkey Ctrl+Alt+Shift+0 / Ctrl+C / panic hook.
    fn reset_software(&self);
}
