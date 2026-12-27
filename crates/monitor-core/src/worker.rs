//! Worker-очередь управления яркостью.
//!
//! DDC/CI никогда не вызывается синхронно из UI-потока: на каждый монитор
//! заводится отдельный tokio-таск с unbounded-очередью команд. При быстром
//! перетаскивании ползунка промежуточные значения коалесцируются (debounce):
//! в железо уходит только последнее актуальное значение. Транзиентные I²C-ошибки
//! ретраятся согласно [`WorkerConfig`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::backend::{BackendError, MonitorBackend};
use crate::models::{MonitorId, MonitorInfo};

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Окно коалесции: пока ползунок двигают, промежуточные значения отбрасываются;
    /// по истечении окна в железо уходит только последнее значение.
    pub debounce: Duration,
    /// Максимальное число попыток (включая первую) при транзиентных ошибках.
    pub max_attempts: usize,
    /// Пауза между попытками при транзиентных I²C-ошибках.
    pub retry_delay: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(40),
            max_attempts: 3,
            retry_delay: Duration::from_millis(50),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("worker task for monitor {0} is gone")]
    TaskGone(String),

    /// Команда superseded более новой — Intermediate-значение отброшено coalescing'ом.
    #[error("command superseded by a newer one (coalescing)")]
    Superseded,

    #[error(transparent)]
    Backend(#[from] BackendError),
}

enum Command {
    SetBrightness {
        value: u8,
        reply: oneshot::Sender<SetResult>,
    },
    SetVcp {
        code: u8,
        value: u8,
        reply: oneshot::Sender<SetResult>,
    },
    Shutdown,
}

/// Результат применения команды к железу.
#[derive(Debug)]
pub struct SetResult {
    pub monitor: MonitorId,
    pub value: u8,
    pub result: Result<(), BackendError>,
}

struct MonitorTask {
    tx: mpsc::UnboundedSender<Command>,
    join: JoinHandle<()>,
}

/// Очередь управления яркостью: по таску на монитор с coalescing/debounce
/// и ретраями транзиентных ошибок.
pub struct BrightnessWorker {
    backend: Arc<dyn MonitorBackend>,
    config: WorkerConfig,
    tasks: Mutex<HashMap<MonitorId, MonitorTask>>,
}

impl BrightnessWorker {
    pub fn new(backend: Arc<dyn MonitorBackend>, config: WorkerConfig) -> Self {
        Self {
            backend,
            config,
            tasks: Mutex::new(HashMap::new()),
        }
    }

    /// Поставить яркость в очередь. Возвращает результат после фактического
    /// применения к бэкенду (с коалесцией и ретраями). Если команда была
    /// superseded более новой — [`WorkerError::Superseded`].
    pub async fn set_brightness(&self, id: &MonitorId, value: u8) -> Result<(), WorkerError> {
        let (reply, rx) = oneshot::channel();
        self.ensure_task(id)
            .send(Command::SetBrightness { value, reply })
            .map_err(|_| WorkerError::TaskGone(id.to_string()))?;
        match rx.await {
            Ok(result) => result.result.map_err(WorkerError::Backend),
            Err(_) => Err(WorkerError::Superseded),
        }
    }

    /// То же для произвольного VCP-кода.
    pub async fn set_vcp(&self, id: &MonitorId, code: u8, value: u8) -> Result<(), WorkerError> {
        let (reply, rx) = oneshot::channel();
        self.ensure_task(id)
            .send(Command::SetVcp { code, value, reply })
            .map_err(|_| WorkerError::TaskGone(id.to_string()))?;
        match rx.await {
            Ok(result) => result.result.map_err(WorkerError::Backend),
            Err(_) => Err(WorkerError::Superseded),
        }
    }

    /// Чтение яркости напрямую (чтения редки и не коалесцируются).
    pub async fn get_brightness(&self, id: &MonitorId) -> Result<u8, BackendError> {
        self.backend.get_brightness(id).await
    }

    /// Чтение произвольного VCP-кода напрямую.
    pub async fn get_vcp(&self, id: &MonitorId, code: u8) -> Result<u8, BackendError> {
        self.backend.get_vcp(id, code).await
    }

    pub async fn list_monitors(&self) -> Result<Vec<MonitorInfo>, BackendError> {
        self.backend.list_monitors().await
    }

    /// Аккуратно остановить все таски и дождаться их завершения.
    pub async fn shutdown(&self) {
        let tasks = {
            let mut guard = self
                .tasks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *guard)
        };
        for task in tasks.values() {
            let _ = task.tx.send(Command::Shutdown);
        }
        for (_, task) in tasks {
            let _ = task.join.await;
        }
    }

    fn ensure_task(&self, id: &MonitorId) -> mpsc::UnboundedSender<Command> {
        let mut guard = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(task) = guard.get(id) {
            return task.tx.clone();
        }
        let (tx, join) = self.spawn_monitor_task(id.clone());
        guard.insert(
            id.clone(),
            MonitorTask {
                tx: tx.clone(),
                join,
            },
        );
        tx
    }

    fn spawn_monitor_task(
        &self,
        id: MonitorId,
    ) -> (mpsc::UnboundedSender<Command>, JoinHandle<()>) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let backend = self.backend.clone();
        let config = self.config.clone();

        let join = tokio::spawn(async move {
            loop {
                // Ждём первую команду; если все sender'ы удалены — выходим.
                let Some(mut latest) = rx.recv().await else {
                    break;
                };
                // Coalescing: дренируем очередь, оставляем только последнюю команду.
                while let Ok(cmd) = rx.try_recv() {
                    latest = cmd;
                }
                if matches!(latest, Command::Shutdown) {
                    break;
                }
                // Окно debounce: ждём дальнейших событий ползунка и дренируем снова.
                tokio::time::sleep(config.debounce).await;
                while let Ok(cmd) = rx.try_recv() {
                    latest = cmd;
                }
                if matches!(latest, Command::Shutdown) {
                    break;
                }

                match latest {
                    Command::SetBrightness { value, reply } => {
                        let result = apply_brightness(&backend, &config, &id, value).await;
                        let _ = reply.send(SetResult {
                            monitor: id.clone(),
                            value,
                            result,
                        });
                    }
                    Command::SetVcp { code, value, reply } => {
                        let result = apply_vcp(&backend, &config, &id, code, value).await;
                        let _ = reply.send(SetResult {
                            monitor: id.clone(),
                            value,
                            result,
                        });
                    }
                    Command::Shutdown => break,
                }
            }
        });
        (tx, join)
    }
}

impl Drop for BrightnessWorker {
    fn drop(&mut self) {
        if let Ok(guard) = self.tasks.lock() {
            for task in guard.values() {
                let _ = task.tx.send(Command::Shutdown);
            }
        }
    }
}

/// Применение с ретраями: транзиентные ошибки I²C повторяются до `max_attempts`
/// с паузой `retry_delay`; не-транзиентные ошибки возвращаются сразу.
async fn apply_brightness(
    backend: &Arc<dyn MonitorBackend>,
    config: &WorkerConfig,
    id: &MonitorId,
    value: u8,
) -> Result<(), BackendError> {
    let mut last_err = BackendError::Transient("no attempts made".to_owned());
    for attempt in 1..=config.max_attempts.max(1) {
        match backend.set_brightness(id, value).await {
            Ok(()) => return Ok(()),
            Err(err) => {
                if !err.is_transient() {
                    return Err(err);
                }
                tracing::warn!(monitor = %id, attempt, error = %err, "transient DDC error, retrying");
                last_err = err;
                tokio::time::sleep(config.retry_delay).await;
            }
        }
    }
    Err(last_err)
}

async fn apply_vcp(
    backend: &Arc<dyn MonitorBackend>,
    config: &WorkerConfig,
    id: &MonitorId,
    code: u8,
    value: u8,
) -> Result<(), BackendError> {
    let mut last_err = BackendError::Transient("no attempts made".to_owned());
    for attempt in 1..=config.max_attempts.max(1) {
        match backend.set_vcp(id, code, value).await {
            Ok(()) => return Ok(()),
            Err(err) => {
                if !err.is_transient() {
                    return Err(err);
                }
                tracing::warn!(monitor = %id, attempt, vcp = code, error = %err, "transient DDC error, retrying");
                last_err = err;
                tokio::time::sleep(config.retry_delay).await;
            }
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockBackend;

    fn ddc_id() -> MonitorId {
        MonitorId::new(r"\\.\LCD0\DELL U2723QE (EDID 4C1D)")
    }

    fn fast_config(debounce_ms: u64) -> WorkerConfig {
        WorkerConfig {
            debounce: Duration::from_millis(debounce_ms),
            max_attempts: 3,
            retry_delay: Duration::from_millis(5),
        }
    }

    #[tokio::test]
    async fn coalesces_rapid_slider_moves() {
        let backend = Arc::new(MockBackend::new().with_delay(Duration::from_millis(5)));
        let worker = Arc::new(BrightnessWorker::new(backend.clone(), fast_config(30)));

        // 20 быстрых движений ползунка без ожидания ответа — как при drag.
        let mut handles = Vec::new();
        for value in 1..=20u8 {
            let worker = worker.clone();
            let id = ddc_id();
            handles.push(tokio::spawn(async move {
                worker.set_brightness(&id, value).await
            }));
        }
        let mut results = Vec::new();
        for handle in handles {
            results.push(handle.await.unwrap());
        }
        // Последняя команда применилась, часть промежуточных была отброшена коалесцией.
        assert!(results.iter().any(Result::is_ok));
        assert!(results
            .iter()
            .any(|r| matches!(r, Err(WorkerError::Superseded))));

        worker.shutdown().await;

        let history = backend.set_history();
        assert_eq!(history.last(), Some(&(ddc_id(), 20)));
        assert!(
            history.len() <= 2,
            "ожидалась коалесция промежуточных значений, получено {} записей: {:?}",
            history.len(),
            history
        );
    }

    #[tokio::test]
    async fn retries_transient_failures() {
        let backend = Arc::new(
            MockBackend::new()
                .with_delay(Duration::from_millis(1))
                .with_transient_failures(2),
        );
        let worker = BrightnessWorker::new(backend.clone(), fast_config(1));

        worker.set_brightness(&ddc_id(), 50).await.unwrap();

        // 2 транзиентных сбоя + 1 успех = 3 попытки.
        assert_eq!(backend.set_attempts().len(), 3);
        assert_eq!(backend.set_history(), vec![(ddc_id(), 50)]);
        worker.shutdown().await;
    }

    #[tokio::test]
    async fn gives_up_after_max_attempts() {
        let backend = Arc::new(
            MockBackend::new()
                .with_delay(Duration::from_millis(1))
                .with_set_always_failing(),
        );
        let worker = BrightnessWorker::new(backend.clone(), fast_config(1));

        let err = worker.set_brightness(&ddc_id(), 50).await.unwrap_err();
        assert!(matches!(
            err,
            WorkerError::Backend(BackendError::Transient(_))
        ));
        assert_eq!(backend.set_attempts().len(), 3);
        worker.shutdown().await;
    }

    #[tokio::test]
    async fn unknown_monitor_returns_not_found_without_retries() {
        let backend = Arc::new(MockBackend::new().with_delay(Duration::from_millis(1)));
        let worker = BrightnessWorker::new(backend.clone(), fast_config(1));

        let err = worker
            .set_brightness(&MonitorId::new("no-such-monitor"), 50)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            WorkerError::Backend(BackendError::NotFound(_))
        ));
        // NotFound — не транзиентная ошибка, ретраев не было.
        assert!(backend.set_attempts().is_empty());
        worker.shutdown().await;
    }

    #[tokio::test]
    async fn vcp_set_and_read_through_worker() {
        let backend = Arc::new(MockBackend::new().with_delay(Duration::from_millis(1)));
        let worker = BrightnessWorker::new(backend.clone(), fast_config(1));

        worker.set_vcp(&ddc_id(), 0x12, 70).await.unwrap();
        assert_eq!(worker.get_vcp(&ddc_id(), 0x12).await.unwrap(), 70);
        worker.shutdown().await;
    }
}
