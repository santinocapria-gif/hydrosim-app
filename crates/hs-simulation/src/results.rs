//! Resultados de una corrida: una carpeta con GeoTIFF, `serie.csv`, el trabajo
//! que la generó (`corrida.json`) y, sólo si terminó, `resumen.json`.

use hs_core::{HsError, HsResult};
use hs_gis::Raster;
use hs_model::surface::Equations;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const JOB_FILE: &str = "corrida.json";
pub const SUMMARY_FILE: &str = "resumen.json";
pub const SERIES_FILE: &str = "serie.csv";
/// Nivel de agua por nodo de la red (cota, m).
pub const LEVELS_FILE: &str = "red_niveles.csv";
/// Caudal por enlace (m³/s), positivo en el sentido del enlace.
pub const FLOWS_FILE: &str = "red_caudales.csv";
/// Caudal por boca (m³/s), positivo hacia la red.
pub const EXCHANGE_FILE: &str = "red_intercambio.csv";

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
    /// Primer instante con [`hs_surface::ARRIVAL_DEPTH`] de agua (s).
    Arrival,
    /// Cota de fondo de la malla (m).
    Bed,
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
            Self::Arrival => "llegada_5cm.tif".into(),
            Self::Bed => "fondo.tif".into(),
        }
    }
}

/// Volúmenes de la superficie (m³).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    pub rain: f64,
    pub inflow: f64,
    pub infiltration: f64,
    pub outflow: f64,
    /// De la red a la superficie, por bocas y descargas.
    #[serde(default)]
    pub from_network: f64,
    /// De la superficie a la red.
    #[serde(default)]
    pub to_network: f64,
    pub storage: f64,
    pub error: f64,
    /// Error sobre el volumen ingresado.
    pub relative_error: f64,
}

/// Volúmenes de superficie y red juntas (m³).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct JointBalance {
    pub rain: f64,
    pub surface_inflow: f64,
    /// Caudales externos directos a la red.
    pub network_inflow: f64,
    pub infiltration: f64,
    pub surface_outflow: f64,
    /// Por las descargas que no vuelcan al terreno.
    pub network_outflow: f64,
    /// Desborde de nodos sin comunicación con la superficie.
    pub flooded: f64,
    pub surface_storage: f64,
    pub network_storage: f64,
    /// Entregada por un lado y todavía no recibida por el otro.
    pub transit: f64,
    /// Intercambio interno: captado, devuelto por bocas y por descargas.
    pub captured: f64,
    pub surcharged: f64,
    pub discharged: f64,
    pub error: f64,
    /// Error sobre el volumen inicial más el ingresado.
    pub relative_error: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeResult {
    pub name: String,
    pub invert: f64,
    pub rim: f64,
    /// Nivel máximo (cota, m).
    pub max_level: f64,
    /// Agua perdida por encima de la tapa, sin llegar a la superficie (m³).
    pub flooded: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkResult {
    pub name: String,
    pub max_flow: f64,
    /// Tirante máximo sobre altura útil; sólo conductos.
    pub max_fill: Option<f64>,
}

/// Sumidero o tapa.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpeningResult {
    pub name: String,
    pub max_in: f64,
    pub max_out: f64,
    pub captured: f64,
    pub returned: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkSummary {
    pub name: String,
    pub step_s: f64,
    pub balance: JointBalance,
    /// Error de continuidad que informa el propio SWMM (%).
    pub swmm_continuity_pct: f64,
    pub nodes: Vec<NodeResult>,
    pub links: Vec<LinkResult>,
    pub openings: Vec<OpeningResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub model: String,
    pub version: String,
    pub finished_utc: chrono::DateTime<chrono::Utc>,
    pub wall_s: f64,
    pub cell_size: f64,
    pub active_cells: usize,
    /// Celdas que tendría la malla con todas del tamaño más fino; `None` si es
    /// así.
    #[serde(default)]
    pub uniform_cells: Option<usize>,
    pub blocked_cells: usize,
    pub duration_s: f64,
    #[serde(default)]
    pub equations: Equations,
    /// Placa de video usada; vacío si se calculó en la CPU.
    #[serde(default)]
    pub device: Option<String>,
    /// Instantes guardados (s).
    pub times: Vec<f64>,
    pub steps: u64,
    pub dt_min: f64,
    pub max_depth: f64,
    pub max_speed: f64,
    pub max_froude: f64,
    pub balance: Balance,
    pub boundaries: Vec<String>,
    #[serde(default)]
    pub network: Option<NetworkSummary>,
    pub warnings: Vec<String>,
}

impl Summary {
    /// Área donde se calculó (m²).
    pub fn domain_m2(&self) -> f64 {
        self.uniform_cells.unwrap_or(self.active_cells) as f64 * self.cell_size.powi(2)
    }
}

/// Encabezados y columnas.
pub type Table = (Vec<String>, Vec<Vec<f64>>);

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
    pub fn series(&self) -> HsResult<Table> {
        self.table(SERIES_FILE)
    }

    /// Lee una de las tablas `.csv` de la corrida. La primera columna es el
    /// tiempo (s).
    pub fn table(&self, file: &str) -> HsResult<Table> {
        read_table(&self.dir, file)
    }
}

/// Tabla de una corrida terminada o en marcha.
pub fn read_table(dir: &Path, file: &str) -> HsResult<Table> {
    let text = std::fs::read_to_string(dir.join(file))?;
    // Una última línea sin terminar se está escribiendo todavía.
    let mut lines = text[..text.rfind('\n').map_or(0, |k| k + 1)].lines();
    let head: Vec<String> = lines
        .next()
        .unwrap_or("")
        .split(';')
        .map(str::to_string)
        .collect();
    let mut cols = vec![Vec::new(); head.len()];
    for l in lines {
        for (c, v) in cols.iter_mut().zip(l.split(';')) {
            c.push(
                v.parse().map_err(|_| {
                    HsError::CorruptProject(format!("{file}: valor ilegible '{v}'"))
                })?,
            );
        }
    }
    Ok((head, cols))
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
