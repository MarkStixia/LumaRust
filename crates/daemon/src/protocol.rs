//! Протокол IPC: newline-delimited JSON между daemon и клиентами (CLI/UI).
//!
//! Каждая строка — один JSON-объект. Клиент шлёт [`Request`], daemon отвечает
//! [`Response`]. Тег `type` выбирает вариант enum'а.

use monitor_core::models::MonitorInfo;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Request {
    /// Список мониторов с текущей яркостью.
    List,
    /// Живость daemon.
    Ping,
    /// Прочитать яркость монитора.
    Get { id: String },
    /// Установить яркость (0..=100).
    Set { id: String, value: u8 },
    /// Относительная подстройка (например, `-10` или `+10`).
    Offset { id: String, delta: i16 },
    /// Прочитать произвольный VCP-код.
    VcpGet { id: String, code: u8 },
    /// Установить произвольный VCP-код.
    VcpSet { id: String, code: u8, value: u8 },
    /// Установить яркость встроенной панели (первый WMI-монитор).
    Panel { value: u8 },
    /// Аварийный сброс программного затемнения: скрыть оверлеи, восстановить gamma LUT.
    ResetSoftware,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Response {
    Pong,
    Monitors { monitors: Vec<MonitorInfo> },
    Brightness { value: u8 },
    Vcp { code: u8, value: u8 },
    Ok,
    Err { message: String },
}
