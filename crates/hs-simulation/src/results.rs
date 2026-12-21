//! Resultados de una corrida: una carpeta con GeoTIFF, `serie.csv`, el trabajo
//! que la generó (`corrida.json`) y, sólo si terminó, `resumen.json`.

use hs_core::{HsError, HsResult};
use hs_gis::Raster;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const JOB_FILE: &str = "corrida.json";
pub const SUMMARY_FILE: &str = "resumen.json";
pub const SERIES_FILE: &str = "serie.csv";

/// Mapa de una corrida. Los instantáneos llevan el índice del instante.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Depth(usize),
    VelocityEast(usize),
    VelocityNorth(usize),
    MaxDepth,
    MaxSpeed,
    /// Máximo de tirante por velocidad simultáneos (m²/s).
    MaxDepthSpeed,
    /// Primer instante con agua en movimiento (s).
    Arrival,
}

impl Field {
    pub fn file(self) -> String {
        match self {
            Self::Depth(k) => format!("tirante_{k:04}.tif"),
            Self::VelocityEast(k) => format!("vel_este_{k:04}.tif"),
            Self::VelocityNorth(k) => format!("vel_norte_{k:04}.tif"),
            Self::MaxDepth => "max_tirante.tif".into(),
            Self::MaxSpeed => "max_velocidad.tif".into(),
            Self::MaxDepthSpeed => "max_hv.tif".into(),
            Self::Arrival => "llegada.tif".into(),
        }
    }
}

/// Volúmenes de la corrida (m³).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    pub rain: f64,
    pub inflow: f64,
    pub infiltration: f64,
    pub outflow: f64,
    pub storage: f64,
    pub error: f64,
    /// Error sobre el volumen ingresado.
    pub relative_error: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub model: String,
    pub version: String,
    pub finished_utc: chrono::DateTime<chrono::Utc>,
    pub wall_s: f64,
    pub cell_size: f64,
    pub active_cells: usize,
    pub blocked_cells: usize,
    pub duration_s: f64,
    /// Instantes guardados (s).
    pub times: Vec<f64>,
    pub steps: u64,
    pub dt_min: f64,
    pub max_depth: f64,
    pub max_speed: f64,
    pub max_froude: f64,
    pub balance: Balance,
    pub boundaries: Vec<String>,
    pub warnings: Vec<String>,
}

/// Corrida terminada en disco.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub dir: PathBuf,
    pub summary: Summary,
}

impl Run {
    pub fn open(dir: &Path) -> HsResult<Self> {
        let text = std::fs::read_to_string(dir.join(SUMMARY_FILE))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            summary: serde_json::from_str(&text)
                .map_err(|e| HsError::CorruptProject(format!("{SUMMARY_FILE}: {e}")))?,
        })
    }

    pub fn load(&self, f: Field) -> HsResult<Raster> {
        Ok(hs_gis::read_raster(&self.dir.join(f.file()))?.0)
    }

    /// Encabezados y columnas de la serie temporal.
    pub fn series(&self) -> HsResult<(Vec<String>, Vec<Vec<f64>>)> {
        let text = std::fs::read_to_string(self.dir.join(SERIES_FILE))?;
        let mut lines = text.lines();
        let head: Vec<String> = lines
            .next()
            .unwrap_or("")
            .split(';')
            .map(str::to_string)
            .collect();
        let mut cols = vec![Vec::new(); head.len()];
        for l in lines {
            for (c, v) in cols.iter_mut().zip(l.split(';')) {
                c.push(v.parse().map_err(|_| {
                    HsError::CorruptProject(format!("{SERIES_FILE}: valor ilegible '{v}'"))
                })?);
            }
        }
        Ok((head, cols))
    }
}

/// Carpeta de corridas 2D del proyecto.
pub fn runs_dir(root: &Path) -> PathBuf {
    root.join("runs").join("2d")
}

/// Carpeta nueva para una corrida: nombre del modelo y fecha.
pub fn new_run_dir(root: &Path, m: &hs_model::surface::SurfaceModel) -> PathBuf {
    let name: String = m
        .name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%3f");
    runs_dir(root).join(format!("{name}-{stamp}"))
}

/// Corridas terminadas del proyecto, la más reciente primero.
pub fn list_runs(root: &Path) -> Vec<Run> {
    let Ok(dirs) = std::fs::read_dir(runs_dir(root)) else {
        return Vec::new();
    };
    let mut runs: Vec<Run> = dirs
        .filter_map(|d| Run::open(&d.ok()?.path()).ok())
        .collect();
    runs.sort_by_key(|r| std::cmp::Reverse(r.summary.finished_utc));
    runs
}
