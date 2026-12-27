//! Кроссплатформенные модели мониторов.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Стабильный непрозрачный идентификатор монитора.
///
/// На Windows:
/// - DDC/CI-мониторы: physical monitor path (`\\.\LCD0\...`) либо хэш серийника EDID;
/// - встроенные экраны ноутбука: `InstanceName` из WMI `root\wmi`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MonitorId(pub String);

impl MonitorId {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MonitorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Способ управления монитором.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionType {
    /// Внешний монитор по DDC/CI (VCP-код 0x10).
    DdcCi,
    /// Встроенный экран ноутбука через WMI `root\wmi` (`WmiMonitorBrightness`).
    Wmi,
    /// HDR-монитор: яркость SDR-контента через `DISPLAYCONFIG_DEVICE_INFO_SET_SDR_WHITE_LEVEL`.
    SdrWhiteLevel,
    /// Оверлей/вторичный путь (например, виртуальный дисплейный драйвер).
    Overlay,
}

/// Способ затемнения монитора: аппаратный или программный.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BackendKind {
    /// Аппаратное управление: DDC/CI (VCP 0x10), WMI `WmiMonitorBrightness` или SDR white level.
    #[default]
    Hardware,
    /// Программное затемнение: borderless layered-window поверх дисплея (alpha ≤ 217).
    SoftwareOverlay,
    /// Программная гамма-кривая через `SetDeviceGammaRamp` (только SDR-панели).
    Gamma,
}

/// Аппаратный диапазон яркости монитора (min/max VCP 0x10 либо 0..=100 для WMI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrightnessRange {
    pub min: u8,
    pub max: u8,
}

/// Полное описание монитора для UI и конфига.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: MonitorId,
    /// Человекочитаемое имя (модель из EDID либо friendly name из WMI).
    pub name: String,
    pub connection: ConnectionType,
    pub range: BrightnessRange,
    /// Последняя известная яркость (0..=100 после нормализации).
    pub current_brightness: u8,
    /// Поддерживаемые монитором VCP-коды (0x10 — яркость, 0x12 — контраст и т.д.).
    pub supported_vcp_codes: Vec<u8>,
    /// Нужна ли кривая нормализации: у многих мониторов аппаратная гамма нелинейна,
    /// поэтому линейное отображение 0–100% выглядит неверно.
    pub needs_normalization: bool,
    /// Способ затемнения: аппаратный (`Hardware`) или программный (`SoftwareOverlay`/`Gamma`).
    #[serde(default)]
    pub backend_kind: BackendKind,
}
