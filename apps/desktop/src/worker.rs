//! Lanzamiento y lectura del proceso `hydrosim-worker`.

use serde::Deserialize;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

/// Espejo de `WorkerMessage` del worker (protocolo v0).
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkerMessage {
    Started {
        engine_version: i32,
        nodes: usize,
        links: usize,
    },
    Progress {
        elapsed_s: f64,
    },
    Finished {
        steps: u64,
        elapsed_s: f64,
        runoff_continuity_pct: f32,
        routing_continuity_pct: f32,
        report: PathBuf,
    },
    Failed {
        error: String,
    },
}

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

/// Lanza una corrida SWMM. Los mensajes llegan por el canal devuelto.
pub fn spawn_swmm(inp: &Path, out_dir: &Path) -> std::io::Result<Receiver<WorkerMessage>> {
    let mut child = Command::new(worker_exe())
        .arg("swmm")
        .arg("--inp")
        .arg(inp)
        .arg("--out-dir")
        .arg(out_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout piped");
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut finished = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            match serde_json::from_str::<WorkerMessage>(&line) {
                Ok(m) => {
                    finished |= matches!(
                        m,
                        WorkerMessage::Finished { .. } | WorkerMessage::Failed { .. }
                    );
                    if tx.send(m).is_err() {
                        break;
                    }
                }
                Err(e) => tracing::warn!(%e, line, "mensaje de worker inválido"),
            }
        }
        let status = child.wait();
        if !finished {
            let _ = tx.send(WorkerMessage::Failed {
                error: format!("el proceso worker terminó sin resultado ({status:?})"),
            });
        }
    });
    Ok(rx)
}
