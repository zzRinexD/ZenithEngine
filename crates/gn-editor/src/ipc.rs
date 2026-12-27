//! Puente IPC no bloqueante con la CLI `zenith` (D142).
//!
//! Un hilo de fondo escucha en `127.0.0.1:0` y reenvía las peticiones JSON
//! al hilo principal del editor por un canal `mpsc`. El hilo principal
//! procesa cada petición en su tick y responde por el canal de respuesta
//! síncrono de cada petición.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

/// Callback para despertar el bucle de la UI cuando llega una petición IPC
/// (el editor en reposo usa repintado bajo demanda).
pub type WakeCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Deserialize)]
struct Request {
    command: String,
    args: serde_json::Value,
}

#[derive(Serialize)]
struct Response {
    ok: bool,
    message: String,
}

pub struct IpcRequest {
    pub command: String,
    pub args: serde_json::Value,
    pub responder: Sender<String>,
}

pub struct IpcServer {
    port: u16,
    rx: Receiver<IpcRequest>,
    project_dir: PathBuf,
    stop: Arc<AtomicBool>,
}

impl IpcServer {
    /// Arranca el servidor en un hilo de fondo y escribe el puerto en
    /// `<project_dir>/.zenith/ipc.port`.
    pub fn start(project_dir: PathBuf) -> Result<Self, String> {
        Self::start_with_wake(project_dir, None)
    }

    /// Como [`IpcServer::start`], avisando con `wake` cuando entra una
    /// petición para que la UI la atienda aunque esté en reposo.
    pub fn start_with_wake(
        project_dir: PathBuf,
        wake: Option<WakeCallback>,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("no se pudo abrir el listener IPC: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("no se pudo obtener la dirección del listener IPC: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("no se pudo activar el modo no bloqueante del IPC: {e}"))?;

        let zenith_dir = project_dir.join(".zenith");
        std::fs::create_dir_all(&zenith_dir)
            .map_err(|e| format!("no se pudo crear {}: {e}", zenith_dir.display()))?;
        let port_file = zenith_dir.join("ipc.port");
        std::fs::write(&port_file, port.to_string())
            .map_err(|e| format!("no se pudo escribir {}: {e}", port_file.display()))?;

        let (tx, rx) = mpsc::channel::<IpcRequest>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let tx = tx.clone();
                        let wake = wake.clone();
                        thread::spawn(move || handle_connection(stream, tx, wake));
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
        });

        Ok(Self {
            port,
            rx,
            project_dir,
            stop,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn try_recv(&self) -> Option<IpcRequest> {
        self.rx.try_recv().ok()
    }

    pub fn remove_port_file(&self) {
        let path = self.project_dir.join(".zenith").join("ipc.port");
        // Solo borra el archivo si sigue apuntando a este servidor: así no
        // puede pisar el de otro servidor más reciente del mismo proyecto.
        let is_ours = std::fs::read_to_string(&path)
            .map(|content| content.trim() == self.port.to_string())
            .unwrap_or(false);
        if is_ours {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.remove_port_file();
    }
}

fn handle_connection(mut stream: TcpStream, tx: Sender<IpcRequest>, wake: Option<WakeCallback>) {
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    let parsed: Result<Request, _> = serde_json::from_str(trimmed);
    let (command, args) = match parsed {
        Ok(r) => (r.command, r.args),
        Err(e) => {
            let resp = Response {
                ok: false,
                message: format!("invalid JSON: {e}"),
            };
            let _ = stream.write_all(serde_json::to_string(&resp).unwrap_or_default().as_bytes());
            return;
        }
    };
    let (resp_tx, resp_rx) = mpsc::channel::<String>();
    let req = IpcRequest {
        command,
        args,
        responder: resp_tx,
    };
    if tx.send(req).is_err() {
        return;
    }
    if let Some(wake) = &wake {
        wake();
    }
    // Esperar respuesta del hilo principal (bloquea solo este hilo de conexión).
    let response = resp_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|_| {
            serde_json::to_string(&Response {
                ok: false,
                message: "timeout waiting for editor".into(),
            })
            .unwrap_or_default()
        });
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

pub fn ok_response(message: String) -> String {
    serde_json::to_string(&Response { ok: true, message }).unwrap_or_default()
}

pub fn err_response(message: String) -> String {
    serde_json::to_string(&Response { ok: false, message }).unwrap_or_default()
}
