//! Mock-бэкенд: 1 встроенный экран ноутбука (WMI) + 2 внешних DDC/CI-монитора.
//!
//! Доступен на всех платформах — используется в юнит-тестах и для локального
//! запуска UI/CLI на macOS. Имитирует искусственную задержку каждого операция
//! (по умолчанию 40ms, как реальный DDC/CI) и настраиваемые сбои для проверки ретраев.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use tokio::time::sleep;

use crate::backend::{BackendError, MonitorBackend};
use crate::models::{BackendKind, BrightnessRange, ConnectionType, MonitorId, MonitorInfo};

/// Искусственная задержка каждой операции бэкенда (как реальный DDC/CI ~40ms).
const DEFAULT_DELAY: Duration = Duration::from_millis(40);

pub struct MockBackend {
    delay: Duration,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    monitors: Vec<MonitorInfo>,
    brightness: HashMap<MonitorId, u8>,
    vcp: HashMap<(MonitorId, u8), u8>,
    /// Все вызовы `set_brightness`, включая неудачные.
    set_attempts: Vec<(MonitorId, u8)>,
    /// Только успешные вызовы `set_brightness`.
    set_history: Vec<(MonitorId, u8)>,
    /// Сколько ближайших вызовов `set_brightness` завершится транзиентной ошибкой.
    transient_budget: usize,
    set_always_failing: bool,
    /// Эмуляция программного оверлея: alpha (0..=217) по monitor id.
    overlay_alpha: HashMap<MonitorId, u8>,
}

impl MockBackend {
    pub fn new() -> Self {
        let laptop = MonitorInfo {
            id: MonitorId::new(r"WMI\LENovo\5&3a1f9c2&0&UID1234"),
            name: "Laptop Built-in Display".to_owned(),
            connection: ConnectionType::Wmi,
            range: BrightnessRange { min: 0, max: 100 },
            current_brightness: 60,
            supported_vcp_codes: vec![],
            needs_normalization: false,
            backend_kind: BackendKind::Hardware,
        };
        let dell = MonitorInfo {
            id: MonitorId::new(r"\\.\LCD0\DELL U2723QE (EDID 4C1D)"),
            name: "DELL U2723QE".to_owned(),
            connection: ConnectionType::DdcCi,
            range: BrightnessRange { min: 0, max: 100 },
            current_brightness: 75,
            supported_vcp_codes: vec![0x10, 0x12, 0x14, 0x60],
            needs_normalization: true,
            backend_kind: BackendKind::Hardware,
        };
        let lg = MonitorInfo {
            id: MonitorId::new(r"\\.\LCD1\LG 27UN83A (EDID ACK)"),
            name: "LG 27UN83A".to_owned(),
            connection: ConnectionType::DdcCi,
            range: BrightnessRange { min: 0, max: 100 },
            current_brightness: 40,
            supported_vcp_codes: vec![0x10, 0x12, 0x14],
            needs_normalization: false,
            backend_kind: BackendKind::Hardware,
        };
        // Монитор без аппаратного управления — эмуляция программного оверлея.
        let overlay = MonitorInfo {
            id: MonitorId::new(r"overlay|\\.\DISPLAY3\Virtual Secondary Display"),
            name: "Virtual Secondary Display".to_owned(),
            connection: ConnectionType::Overlay,
            range: BrightnessRange { min: 0, max: 100 },
            current_brightness: 50,
            supported_vcp_codes: vec![],
            needs_normalization: false,
            backend_kind: BackendKind::SoftwareOverlay,
        };

        let mut brightness = HashMap::new();
        let mut vcp = HashMap::new();
        for monitor in [&laptop, &dell, &lg, &overlay] {
            brightness.insert(monitor.id.clone(), monitor.current_brightness);
            for &code in &monitor.supported_vcp_codes {
                // 0x10 (яркость) стартует с текущего значения, остальные VCP — с 50.
                let value = if code == 0x10 {
                    monitor.current_brightness
                } else {
                    50
                };
                vcp.insert((monitor.id.clone(), code), value);
            }
        }

        Self {
            delay: DEFAULT_DELAY,
            state: Mutex::new(State {
                monitors: vec![laptop, dell, lg, overlay],
                brightness,
                vcp,
                ..Default::default()
            }),
        }
    }

    /// Переопределить искусственную задержку операций (в тестах — меньше 40ms).
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Ближайшие `n` вызовов `set_brightness` завершатся транзиентной ошибкой
    /// (проверка политики ретраев worker'а).
    pub fn with_transient_failures(self, n: usize) -> Self {
        {
            let mut state = self.lock();
            state.transient_budget = n;
        }
        self
    }

    /// Все вызовы `set_brightness` завершаются транзиентной ошибкой.
    pub fn with_set_always_failing(self) -> Self {
        {
            let mut state = self.lock();
            state.set_always_failing = true;
        }
        self
    }

    /// Снимок успешных установок яркости `(monitor, value)`.
    pub fn set_history(&self) -> Vec<(MonitorId, u8)> {
        self.lock().set_history.clone()
    }

    /// Снимок всех попыток установки яркости, включая неудачные.
    pub fn set_attempts(&self) -> Vec<(MonitorId, u8)> {
        self.lock().set_attempts.clone()
    }

    /// Текущая alpha программного оверлея для монитора (эмуляция затемнения).
    pub fn overlay_alpha(&self, id: &MonitorId) -> u8 {
        self.lock().overlay_alpha.get(id).copied().unwrap_or(0)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn require_monitor(&self, id: &MonitorId) -> Result<(), BackendError> {
        let state = self.lock();
        if state.monitors.iter().any(|monitor| monitor.id == *id) {
            Ok(())
        } else {
            Err(BackendError::NotFound(id.to_string()))
        }
    }
}

#[async_trait]
impl MonitorBackend for MockBackend {
    async fn list_monitors(&self) -> Result<Vec<MonitorInfo>, BackendError> {
        sleep(self.delay).await;
        Ok(self.lock().monitors.clone())
    }

    async fn get_brightness(&self, id: &MonitorId) -> Result<u8, BackendError> {
        sleep(self.delay).await;
        self.require_monitor(id)?;
        Ok(self.lock().brightness.get(id).copied().unwrap_or(0))
    }

    async fn set_brightness(&self, id: &MonitorId, value: u8) -> Result<(), BackendError> {
        sleep(self.delay).await;
        self.require_monitor(id)?;

        let mut state = self.lock();
        state.set_attempts.push((id.clone(), value));

        if state.set_always_failing {
            return Err(BackendError::Transient(
                "mock: I2C write timeout".to_owned(),
            ));
        }
        if state.transient_budget > 0 {
            state.transient_budget -= 1;
            return Err(BackendError::Transient(
                "mock: I2C arbitration lost".to_owned(),
            ));
        }

        state.brightness.insert(id.clone(), value);
        state.set_history.push((id.clone(), value));

        // Эмуляция программного оверлея: оверлей затемняет монитор, чем ниже яркость —
        // тем плотнее чёрный оверлей. brightness 100% -> alpha 0 (скрыт), 0% -> alpha 217.
        let is_overlay = state
            .monitors
            .iter()
            .any(|m| m.id == *id && m.backend_kind == BackendKind::SoftwareOverlay);
        if is_overlay {
            let alpha = (100u32.saturating_sub(u32::from(value)) * 217 / 100).min(217) as u8;
            tracing::info!(%id, alpha, "mock overlay: set alpha");
            state.overlay_alpha.insert(id.clone(), alpha);
        }
        Ok(())
    }

    async fn get_vcp(&self, id: &MonitorId, code: u8) -> Result<u8, BackendError> {
        sleep(self.delay).await;
        self.require_monitor(id)?;

        let state = self.lock();
        let monitor = state
            .monitors
            .iter()
            .find(|monitor| monitor.id == *id)
            .ok_or_else(|| BackendError::NotFound(id.to_string()))?;
        if !monitor.supported_vcp_codes.contains(&code) {
            return Err(BackendError::Unsupported(format!("{id}: VCP 0x{code:02X}")));
        }
        Ok(state.vcp.get(&(id.clone(), code)).copied().unwrap_or(0))
    }

    async fn set_vcp(&self, id: &MonitorId, code: u8, value: u8) -> Result<(), BackendError> {
        sleep(self.delay).await;
        self.require_monitor(id)?;

        let mut state = self.lock();
        let monitor = state
            .monitors
            .iter()
            .find(|monitor| monitor.id == *id)
            .ok_or_else(|| BackendError::NotFound(id.to_string()))?;
        if !monitor.supported_vcp_codes.contains(&code) {
            return Err(BackendError::Unsupported(format!("{id}: VCP 0x{code:02X}")));
        }
        state.vcp.insert((id.clone(), code), value);
        Ok(())
    }

    fn release(&self) {
        tracing::debug!("mock backend released");
    }

    fn reset_software(&self) {
        let mut state = self.lock();
        // Скрыть все оверлеи (alpha 0) и вернуть яркость overlay-мониторов к 100%.
        for id in state.overlay_alpha.keys().cloned().collect::<Vec<_>>() {
            state.overlay_alpha.insert(id, 0);
        }
        let overlay_ids: Vec<MonitorId> = state
            .monitors
            .iter()
            .filter(|m| m.backend_kind == BackendKind::SoftwareOverlay)
            .map(|m| m.id.clone())
            .collect();
        for id in overlay_ids {
            state.brightness.insert(id, 100);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ddc_id() -> MonitorId {
        MonitorId::new(r"\\.\LCD0\DELL U2723QE (EDID 4C1D)")
    }

    fn fast() -> MockBackend {
        MockBackend::new().with_delay(Duration::from_millis(1))
    }

    #[tokio::test]
    async fn lists_four_monitors() {
        let backend = fast();
        let monitors = backend.list_monitors().await.unwrap();
        assert_eq!(monitors.len(), 4);
        assert_eq!(
            monitors
                .iter()
                .filter(|m| m.connection == ConnectionType::DdcCi)
                .count(),
            2
        );
        assert_eq!(
            monitors
                .iter()
                .filter(|m| m.connection == ConnectionType::Wmi)
                .count(),
            1
        );
        assert_eq!(
            monitors
                .iter()
                .filter(|m| m.connection == ConnectionType::Overlay)
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn reset_software_hides_overlays() {
        let backend = fast();
        let overlay_id = MonitorId::new(r"overlay|\\.\DISPLAY3\Virtual Secondary Display");
        backend.set_brightness(&overlay_id, 0).await.unwrap();
        assert_eq!(backend.overlay_alpha(&overlay_id), 217);
        backend.reset_software();
        // После сброса оверлей скрыт (alpha 0), яркость overlay-монитора = 100%.
        assert_eq!(backend.overlay_alpha(&overlay_id), 0);
        assert_eq!(backend.get_brightness(&overlay_id).await.unwrap(), 100);
    }

    #[tokio::test]
    async fn overlay_monitor_emulates_alpha() {
        let backend = fast();
        let overlay_id = MonitorId::new(r"overlay|\\.\DISPLAY3\Virtual Secondary Display");
        backend.set_brightness(&overlay_id, 100).await.unwrap();
        // 100% -> alpha 0 (оверлей скрыт, SW_HIDE).
        assert_eq!(backend.overlay_alpha(&overlay_id), 0);
        backend.set_brightness(&overlay_id, 50).await.unwrap();
        // 50% -> alpha 108 ((100-50) * 217 / 100).
        assert_eq!(backend.overlay_alpha(&overlay_id), 108);
        backend.set_brightness(&overlay_id, 0).await.unwrap();
        // 0% -> alpha 217 (жёсткий кламп 85%).
        assert_eq!(backend.overlay_alpha(&overlay_id), 217);
    }

    #[tokio::test]
    async fn set_get_brightness_roundtrip() {
        let backend = fast();
        backend.set_brightness(&ddc_id(), 80).await.unwrap();
        assert_eq!(backend.get_brightness(&ddc_id()).await.unwrap(), 80);
    }

    #[tokio::test]
    async fn unknown_monitor_returns_not_found() {
        let backend = fast();
        let err = backend
            .set_brightness(&MonitorId::new("no-such-monitor"), 50)
            .await
            .unwrap_err();
        assert!(matches!(err, BackendError::NotFound(_)));
    }

    #[tokio::test]
    async fn unsupported_vcp_code_is_rejected() {
        let backend = fast();
        let err = backend.get_vcp(&ddc_id(), 0x99).await.unwrap_err();
        assert!(matches!(err, BackendError::Unsupported(_)));
    }

    #[tokio::test]
    async fn transient_failures_are_counted() {
        let backend = fast().with_transient_failures(2);
        for _ in 0..2 {
            let err = backend.set_brightness(&ddc_id(), 50).await.unwrap_err();
            assert!(matches!(err, BackendError::Transient(_)));
        }
        backend.set_brightness(&ddc_id(), 50).await.unwrap();
        assert_eq!(backend.set_attempts().len(), 3);
        assert_eq!(backend.set_history(), vec![(ddc_id(), 50)]);
    }
}
