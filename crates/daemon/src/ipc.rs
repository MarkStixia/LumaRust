//! IPC-сервер и клиент: newline-delimited JSON поверх локального сокета.
//!
//! На Windows — named pipe `\\.\pipe\lumarust`; на macOS/Linux — unix-сокет
//! в `$XDG_RUNTIME_DIR` (или `/tmp`). Транспорт абстрагирован через
//! `AsyncRead + AsyncWrite`, обработка запросов общая для всех платформ.

#[cfg(unix)]
use std::path::Path;
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use monitor_core::models::{ConnectionType, MonitorId};
use monitor_core::MonitorBackend;

use crate::protocol::{Request, Response};

#[cfg(windows)]
pub const PIPE_NAME: &str = r"\\.\pipe\lumarust";

/// Уведомление об изменении состояния мониторов вне UI (CLI, hotkey, tray).
/// UI подписывается через [`ChangeNotifier::set`] и обновляется из event loop.
pub struct ChangeNotifier {
    inner: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl ChangeNotifier {
    pub fn new() -> Self {
        Self {
            inner: std::sync::Mutex::new(None),
        }
    }

    /// Установить колбэк (вызывается из потока, обработавшего запрос).
    pub fn set(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *self.inner.lock().unwrap_or_else(|p| p.into_inner()) = Some(f);
    }

    /// Оповестить подписчика; если подписчика нет — no-op.
    pub fn fire(&self) {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(f) = guard.as_ref() {
            f();
        }
    }
}

#[cfg(unix)]
pub fn socket_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("lumarust.sock")
}

/// Запустить IPC-сервер (unix-сокет на macOS/Linux).
#[cfg(unix)]
pub async fn run_server(
    backend: Arc<dyn MonitorBackend>,
    notifier: Arc<ChangeNotifier>,
) -> anyhow::Result<()> {
    run_server_at(socket_path(), backend, notifier).await
}

/// Запустить IPC-сервер на конкретном пути unix-сокета (для тестов).
#[cfg(unix)]
pub async fn run_server_at(
    path: std::path::PathBuf,
    backend: Arc<dyn MonitorBackend>,
    notifier: Arc<ChangeNotifier>,
) -> anyhow::Result<()> {
    use tokio::net::UnixListener;
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    tracing::info!(path = %path.display(), "ipc server listening (unix socket)");
    loop {
        let (stream, _) = listener.accept().await?;
        let backend = backend.clone();
        let notifier = notifier.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_stream(stream, backend, notifier).await {
                tracing::warn!(error = %e, "ipc connection error");
            }
        });
    }
}

/// Запустить IPC-сервер (named pipe на Windows).
#[cfg(windows)]
pub async fn run_server(
    backend: Arc<dyn MonitorBackend>,
    notifier: Arc<ChangeNotifier>,
) -> anyhow::Result<()> {
    use tokio::net::windows::named_pipe::ServerOptions;
    let mut server = ServerOptions::new().create(PIPE_NAME)?;
    tracing::info!(pipe = PIPE_NAME, "ipc server listening (named pipe)");
    loop {
        server.connect().await?;
        let backend = backend.clone();
        let notifier = notifier.clone();
        if let Err(e) = handle_stream(&mut server, backend, notifier).await {
            tracing::warn!(error = %e, "ipc connection error");
        }
    }
}

/// Обслуживать одно соединение: читать строки-запросы, писать строки-ответы.
async fn handle_stream<S>(
    stream: S,
    backend: Arc<dyn MonitorBackend>,
    notifier: Arc<ChangeNotifier>,
) -> anyhow::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (rd, mut wr) = tokio::io::split(stream);
    let mut reader = BufReader::new(rd);
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break; // EOF — клиент отключился.
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Request = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                write_response(
                    &mut wr,
                    &Response::Err {
                        message: format!("bad request: {e}"),
                    },
                )
                .await?;
                continue;
            }
        };
        let resp = dispatch(&backend, req, &notifier).await;
        write_response(&mut wr, &resp).await?;
    }
    Ok(())
}

async fn write_response<W>(wr: &mut W, resp: &Response) -> anyhow::Result<()>
where
    W: AsyncWriteExt + Unpin,
{
    let mut out = serde_json::to_string(resp)?;
    out.push('\n');
    wr.write_all(out.as_bytes()).await?;
    wr.flush().await?;
    Ok(())
}

/// Диспетчер запросов в бэкенд. Мутирующие запросы оповещают [`ChangeNotifier`],
/// чтобы UI (или другие клиенты) отразили изменение яркости.
pub async fn dispatch(
    backend: &Arc<dyn MonitorBackend>,
    req: Request,
    notifier: &ChangeNotifier,
) -> Response {
    match req {
        Request::Ping => Response::Pong,
        Request::List => match backend.list_monitors().await {
            Ok(monitors) => Response::Monitors { monitors },
            Err(e) => Response::Err {
                message: e.to_string(),
            },
        },
        Request::Get { id } => {
            let id = MonitorId::new(id);
            match backend.get_brightness(&id).await {
                Ok(value) => Response::Brightness { value },
                Err(e) => Response::Err {
                    message: e.to_string(),
                },
            }
        }
        Request::Set { id, value } => {
            let id = MonitorId::new(id);
            match backend.set_brightness(&id, value).await {
                Ok(()) => {
                    notifier.fire();
                    Response::Ok
                }
                Err(e) => Response::Err {
                    message: e.to_string(),
                },
            }
        }
        Request::Offset { id, delta } => {
            let id = MonitorId::new(id);
            match backend.get_brightness(&id).await {
                Ok(cur) => {
                    let next = (i32::from(cur) + i32::from(delta)).clamp(0, 100) as u8;
                    match backend.set_brightness(&id, next).await {
                        Ok(()) => {
                            notifier.fire();
                            Response::Ok
                        }
                        Err(e) => Response::Err {
                            message: e.to_string(),
                        },
                    }
                }
                Err(e) => Response::Err {
                    message: e.to_string(),
                },
            }
        }
        Request::VcpGet { id, code } => {
            let id = MonitorId::new(id);
            match backend.get_vcp(&id, code).await {
                Ok(value) => Response::Vcp { code, value },
                Err(e) => Response::Err {
                    message: e.to_string(),
                },
            }
        }
        Request::VcpSet { id, code, value } => {
            let id = MonitorId::new(id);
            match backend.set_vcp(&id, code, value).await {
                Ok(()) => {
                    notifier.fire();
                    Response::Ok
                }
                Err(e) => Response::Err {
                    message: e.to_string(),
                },
            }
        }
        Request::Panel { value } => {
            // Встроенная панель — первый WMI-монитор.
            match backend.list_monitors().await {
                Ok(monitors) => match monitors
                    .iter()
                    .find(|m| m.connection == ConnectionType::Wmi)
                {
                    Some(m) => match backend.set_brightness(&m.id, value).await {
                        Ok(()) => {
                            notifier.fire();
                            Response::Ok
                        }
                        Err(e) => Response::Err {
                            message: e.to_string(),
                        },
                    },
                    None => Response::Err {
                        message: "no internal (WMI) panel found".to_owned(),
                    },
                },
                Err(e) => Response::Err {
                    message: e.to_string(),
                },
            }
        }
        Request::ResetSoftware => {
            backend.reset_software();
            notifier.fire();
            Response::Ok
        }
    }
}

/// Подключиться к daemon'у и отправить один запрос, дождаться ответа.
pub async fn request(req: &Request) -> anyhow::Result<Response> {
    connect_and_send(req).await
}

#[cfg(unix)]
async fn connect_and_send(req: &Request) -> anyhow::Result<Response> {
    let stream = tokio::net::UnixStream::connect(socket_path()).await?;
    send_and_recv(stream, req).await
}

#[cfg(windows)]
async fn connect_and_send(req: &Request) -> anyhow::Result<Response> {
    use tokio::net::windows::named_pipe::ClientOptions;
    let stream = ClientOptions::new().open(PIPE_NAME)?;
    send_and_recv(stream, req).await
}

/// Подключение к конкретному unix-сокету (для тестов).
#[cfg(unix)]
pub async fn request_unix(path: &Path, req: &Request) -> anyhow::Result<Response> {
    let stream = tokio::net::UnixStream::connect(path).await?;
    send_and_recv(stream, req).await
}

async fn send_and_recv<S>(stream: S, req: &Request) -> anyhow::Result<Response>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (rd, mut wr) = tokio::io::split(stream);
    let mut line = serde_json::to_string(req)?;
    line.push('\n');
    wr.write_all(line.as_bytes()).await?;
    wr.flush().await?;

    let mut reader = BufReader::new(rd);
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).await?;
    if resp_line.trim().is_empty() {
        anyhow::bail!("daemon closed connection without response");
    }
    Ok(serde_json::from_str(resp_line.trim())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_core::mock::MockBackend;
    use std::time::Duration;

    #[cfg(unix)]
    #[tokio::test]
    async fn ipc_list_roundtrip_over_unix_socket() {
        let backend = Arc::new(MockBackend::new().with_delay(Duration::from_millis(1)));
        let path = std::env::temp_dir().join(format!("lumarust-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let srv = backend.clone();
        let p = path.clone();
        let server = tokio::spawn(async move {
            let _ = run_server_at(p, srv, Arc::new(ChangeNotifier::new())).await;
        });

        // Ждём, пока сервер забиндит сокет.
        for _ in 0..50 {
            if path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let resp = request_unix(&path, &Request::List).await.unwrap();
        match resp {
            Response::Monitors { monitors } => assert_eq!(monitors.len(), 4),
            other => panic!("unexpected response: {other:?}"),
        }

        server.abort();
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ipc_set_and_offset_roundtrip() {
        let backend = Arc::new(MockBackend::new().with_delay(Duration::from_millis(1)));
        let path = std::env::temp_dir().join(format!("lumarust-test2-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let srv = backend.clone();
        let p = path.clone();
        let server = tokio::spawn(async move {
            let _ = run_server_at(p, srv, Arc::new(ChangeNotifier::new())).await;
        });
        for _ in 0..50 {
            if path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let id = r"\\.\LCD0\DELL U2723QE (EDID 4C1D)";
        let resp = request_unix(
            &path,
            &Request::Set {
                id: id.to_owned(),
                value: 80,
            },
        )
        .await
        .unwrap();
        assert!(matches!(resp, Response::Ok));

        let resp = request_unix(
            &path,
            &Request::Offset {
                id: id.to_owned(),
                delta: -10,
            },
        )
        .await
        .unwrap();
        assert!(matches!(resp, Response::Ok));

        let resp = request_unix(&path, &Request::Get { id: id.to_owned() })
            .await
            .unwrap();
        match resp {
            Response::Brightness { value } => assert_eq!(value, 70),
            other => panic!("unexpected: {other:?}"),
        }

        server.abort();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn protocol_serde_roundtrip() {
        let req = Request::Set {
            id: "ddcci|x".to_owned(),
            value: 42,
        };
        let json = serde_json::to_string(&req).unwrap();
        let back: Request = serde_json::from_str(&json).unwrap();
        match back {
            Request::Set { id, value } => {
                assert_eq!(id, "ddcci|x");
                assert_eq!(value, 42);
            }
            _ => panic!("mismatch"),
        }
    }
}
