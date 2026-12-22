//! Protocolo worker → interfaz: un mensaje JSON por línea en stdout.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkerMessage {
    /// Red SWMM abierta.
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
    /// Malla 2D lista; empieza la integración.
    SurfaceStarted {
        active_cells: usize,
        warnings: Vec<String>,
    },
    SurfaceProgress(crate::Progress),
    SurfaceFinished {
        dir: PathBuf,
    },
    /// Prueba de la placa de video, de la malla más chica a la más grande.
    Measured {
        tests: Vec<crate::Measure>,
    },
    Failed {
        error: String,
    },
}
