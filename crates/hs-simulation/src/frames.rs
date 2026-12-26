//! Lectura de los instantes guardados, para el visor. Sirve también con la
//! corrida en marcha: cada instante se anuncia cuando sus archivos están
//! completos.

use crate::prepare::{Job, layer_to_crs, network_to_crs, prepare};
use crate::results::{Field, JOB_FILE, Run};
use hs_core::{HsError, HsResult};
use hs_gis::{GeoTransform, Raster, read_raster, read_value};
use hs_model::hydrology::Hyetograph;
use hs_model::network::Network;
use hs_model::surface::SurfaceModel;
use hs_model::vector::{FeatureClass, Geometry};
use std::path::{Path, PathBuf};

/// Celda fuera del dominio o bloqueada.
pub const OUTSIDE: [f32; 4] = [-1.0, 0.0, 0.0, 0.0];

/// Un instante: por celda, tirante (m), velocidad este y norte (m/s) y un
/// valor sin uso. La cuarta componente permite subirlo tal cual a la GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub width: usize,
    pub height: usize,
    pub cells: Vec<[f32; 4]>,
}

/// Instantes disponibles de una corrida.
#[derive(Debug, Clone, PartialEq)]
pub struct Frames {
    pub dir: PathBuf,
    /// Tiempos (s).
    pub times: Vec<f64>,
}

impl Run {
    pub fn frames(&self) -> Frames {
        Frames {
            dir: self.dir.clone(),
            times: self.summary.times.clone(),
        }
    }
}

impl Frames {
    /// Los primeros `saved` instantes de una corrida en marcha.
    pub fn live(dir: &Path, m: &SurfaceModel, saved: usize) -> Self {
        Self {
            dir: dir.to_path_buf(),
            times: (0..saved)
                .map(|k| (k as f64 * m.output_every_s).min(m.duration_s))
                .collect(),
        }
    }

    pub fn load(&self, k: usize) -> HsResult<Snapshot> {
        let fields = [
            Field::Depth(k),
            Field::VelocityEast(k),
            Field::VelocityNorth(k),
        ];
        let read = |f: Field| Ok::<_, HsError>(read_raster(&self.dir.join(f.file()))?.0);
        let [h, u, v] = std::thread::scope(|s| {
            fields
                .map(|f| s.spawn(move || read(f)))
                .map(|t| t.join().expect("lectura de un instante"))
        });
        let (h, u, v) = (h?, u?, v?);
        if (u.width, u.height) != (h.width, h.height) || (v.width, v.height) != (h.width, h.height)
        {
            return Err(HsError::CorruptProject(format!(
                "los mapas del instante {k} no tienen el mismo tamaño"
            )));
        }
        let cells = (0..h.data.len())
            .map(|c| cell([h.data[c], u.data[c], v.data[c]]))
            .collect();
        Ok(Snapshot {
            width: h.width,
            height: h.height,
            cells,
        })
    }

    /// Estado de la celda que contiene el punto en cada instante. `None` si
    /// cae fuera de la malla.
    pub fn at(&self, p: [f64; 2]) -> HsResult<Option<Vec<[f32; 4]>>> {
        let read = |f: Field| read_value(&self.dir.join(f.file()), p);
        let mut out = Vec::with_capacity(self.times.len());
        for k in 0..self.times.len() {
            let Some(h) = read(Field::Depth(k))? else {
                return Ok(None);
            };
            let u = read(Field::VelocityEast(k))?.unwrap_or(f32::NAN);
            let v = read(Field::VelocityNorth(k))?.unwrap_or(f32::NAN);
            out.push(cell([h, u, v]));
        }
        Ok(Some(out))
    }
}

fn cell([h, u, v]: [f32; 3]) -> [f32; 4] {
    if h.is_nan() || u.is_nan() || v.is_nan() {
        OUTSIDE
    } else {
        [h, u, v, 0.0]
    }
}

/// Lo que no cambia durante la corrida, tal como se simuló.
#[derive(Debug, Clone)]
pub struct RunScene {
    /// Cota de fondo de la malla; `NaN` fuera del dominio.
    pub bed: Raster,
    /// Edificios que bloquean, en el CRS de la malla.
    pub buildings: Vec<Geometry>,
    pub network: Option<Network>,
    /// Tormenta con que se corrió.
    pub rain: Option<Hyetograph>,
}

/// El trabajo que generó una corrida.
pub fn load_job(dir: &Path) -> HsResult<Job> {
    let text = std::fs::read_to_string(dir.join(JOB_FILE))?;
    let mut job: Job = serde_json::from_str(&text)
        .map_err(|e| HsError::CorruptProject(format!("{JOB_FILE}: {e}")))?;
    // El proyecto pudo moverse: la corrida está en `raíz/runs/2d/nombre`.
    if let Some(root) = dir.ancestors().nth(3) {
        job.root = root.to_path_buf();
    }
    Ok(job)
}

pub fn load_scene(dir: &Path) -> HsResult<RunScene> {
    let job = load_job(dir)?;
    let file = dir.join(Field::Bed.file());
    let bed = if file.exists() {
        read_raster(&file)?.0
    } else {
        // Corridas anteriores a la Fase 6: se rearma la misma malla.
        let p = prepare(&job)?;
        let g = &p.grid;
        let z = g.raster(|c| g.z[c] as f32);
        let geo = GeoTransform::north_up(g.origin[0], g.origin[1], g.dx);
        Raster::new(g.nx, g.ny, geo, p.crs.clone(), z)?
    };
    let m = job.surface_model()?;
    let crs = bed
        .crs
        .clone()
        .ok_or_else(|| HsError::CorruptProject("la corrida no tiene CRS".into()))?;
    let mut notes = Vec::new();
    let mut buildings = Vec::new();
    for l in &job.project.vectors {
        if !m.building_layers.contains(&l.id) {
            continue;
        }
        buildings.extend(
            layer_to_crs(l, &crs, &mut notes)?
                .features
                .into_iter()
                .filter(|f| f.class == FeatureClass::Building)
                .map(|f| f.geometry)
                .filter(|g| matches!(g, Geometry::Polygon { .. })),
        );
    }
    let network = match job
        .project
        .networks
        .iter()
        .find(|n| Some(n.id) == m.network)
    {
        Some(n) => Some(network_to_crs(n, &crs, &mut notes)?),
        None => None,
    };
    Ok(RunScene {
        bed,
        buildings,
        network,
        rain: job
            .project
            .storms
            .iter()
            .find(|s| Some(s.id) == m.storm)
            .map(|s| s.hyetograph.clone()),
    })
}
