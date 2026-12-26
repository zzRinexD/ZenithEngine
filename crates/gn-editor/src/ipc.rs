//! Puente IPC no bloqueante con la CLI `zenith` (D142).
//!
//! Un hilo de fondo escucha en `127.0.0.1:0` y reenvía las peticiones JSON
//! al hilo principal del editor por un canal `mpsc`. El hilo principal
//! procesa cada petición en su tick y responde por el canal de respuesta
//! síncrono de cada petición.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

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
}

impl IpcServer {
    /// Arranca el servidor en un hilo de fondo y escribe el puerto en
    /// `<project_dir>/.zenith/ipc.port`.
    pub fn start(project_dir: PathBuf) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("no se pudo abrir el listener IPC: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?
            .port();

        let zenith_dir = project_dir.join(".zenith");
        std::fs::create_dir_all(&zenith_dir)
            .map_err(|e| format!("no se pudo crear .zenith: {e}"))?;
        std::fs::write(zenith_dir.join("ipc.port"), port.to_string())
            .map_err(|e| format!("no se pudo escribir ipc.port: {e}"))?;

        let (tx, rx) = mpsc::channel::<IpcRequest>();
        thread::spawn(move || {
            for incoming in listener.incoming() {
                let Ok(stream) = incoming else { continue };
                let tx = tx.clone();
                thread::spawn(move || handle_connection(stream, tx));
            }
        });

        Ok(Self {
            port,
            rx,
            project_dir,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn try_recv(&self) -> Option<IpcRequest> {
        self.rx.try_recv().ok()
    }

    pub fn remove_port_file(&self) {
        let _ = std::fs::remove_file(self.project_dir.join(".zenith").join("ipc.port"));
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.remove_port_file();
    }
}

fn handle_connection(mut stream: TcpStream, tx: Sender<IpcRequest>) {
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
