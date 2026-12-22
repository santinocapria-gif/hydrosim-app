//! Lanzamiento y lectura del proceso `hydrosim-worker`.

pub use hs_simulation::protocol::WorkerMessage;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

/// Ruta del ejecutable worker: junto al ejecutable actual.
fn worker_exe() -> PathBuf {
    let name = if cfg!(windows) {
        "hydrosim-worker.exe"
    } else {
        "hydrosim-worker"
    };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Proceso en marcha.
pub struct Worker {
    child: Arc<Mutex<Child>>,
    pub rx: Receiver<WorkerMessage>,
}

impl Worker {
    /// Corta el proceso; llega igual un `Failed` por el canal.
    pub fn kill(&self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
        }
    }
}

/// Lanza una corrida SWMM.
pub fn spawn_swmm(inp: &Path, out_dir: &Path) -> std::io::Result<Worker> {
    let mut c = Command::new(worker_exe());
    c.arg("swmm").arg("--inp").arg(inp);
    spawn(c.arg("--out-dir").arg(out_dir), Vec::new())
}

/// Lanza una corrida de superficie 2D.
pub fn spawn_surface(job: &hs_simulation::Job, out_dir: &Path) -> std::io::Result<Worker> {
    let mut c = Command::new(worker_exe());
    spawn(
        c.arg("surface").arg("--out-dir").arg(out_dir),
        serde_json::to_vec(job)?,
    )
}

/// Prueba la placa de video.
pub fn spawn_measure() -> std::io::Result<Worker> {
    spawn(Command::new(worker_exe()).arg("measure"), Vec::new())
}

fn spawn(c: &mut Command, input: Vec<u8>) -> std::io::Result<Worker> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Sin ventana de consola.
        c.creation_flags(0x0800_0000);
    }
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout piped");
    let mut stdin = child.stdin.take().expect("stdin piped");
    let child = Arc::new(Mutex::new(child));
    let (tx, rx) = channel();
    let handle = child.clone();
    std::thread::spawn(move || {
        // Si el proceso murió, lo informa la lectura de abajo.
        let _ = stdin.write_all(&input);
        drop(stdin);
        let mut finished = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            match serde_json::from_str::<WorkerMessage>(&line) {
                Ok(m) => {
                    finished |= matches!(
                        m,
                        WorkerMessage::Finished { .. }
                            | WorkerMessage::SurfaceFinished { .. }
                            | WorkerMessage::Measured { .. }
                            | WorkerMessage::Failed { .. }
                    );
                    if tx.send(m).is_err() {
                        break;
                    }
                }
                Err(e) => tracing::warn!(%e, line, "mensaje de worker inválido"),
            }
        }
        let status = handle.lock().map(|mut c| c.wait());
        if !finished {
            let _ = tx.send(WorkerMessage::Failed {
                error: format!("el proceso de cálculo terminó sin resultado ({status:?})"),
            });
        }
    });
    Ok(Worker { child, rx })
}
