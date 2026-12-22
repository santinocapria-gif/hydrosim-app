//! Resultados a lo largo de una línea: perfil y caudal que la cruza.

use crate::map::Section;
use hs_core::{HsError, HsResult};
use hs_gis::{Crs, GeoTransform, Raster};
use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
use hs_simulation::frames::load_scene;
use hs_simulation::{Field, Run, Snapshot};

/// Líneas de clase "Sección de resultados" de las capas, en `crs`. Se numeran
/// en el orden del proyecto.
pub fn sections(layers: &[VectorLayer], crs: &Crs) -> HsResult<Vec<Section>> {
    let mut out = Vec::new();
    for l in layers {
        if !l.features.iter().any(|f| f.class == FeatureClass::Section) {
            continue;
        }
        let l = hs_simulation::prepare::layer_to_crs(l, crs, &mut Vec::new())?;
        for f in l.features {
            if let (FeatureClass::Section, Geometry::LineString(v)) = (f.class, f.geometry) {
                out.push(Section {
                    name: format!("Sección {}", out.len() + 1),
                    points: v.iter().map(|p| [p[0], p[1]]).collect(),
                });
            }
        }
    }
    Ok(out)
}

/// Tramo de la línea dentro de una sola celda.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    /// Progresivas de sus extremos (m).
    pub from: f64,
    pub to: f64,
    /// Celda; `None` fuera de la malla.
    pub cell: Option<usize>,
    /// Dirección unitaria `[este, norte]`.
    pub dir: [f64; 2],
}

/// Parte la línea en los cruces con la cuadrícula.
pub fn pieces(line: &[[f64; 2]], geo: &GeoTransform, nx: usize, ny: usize) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut start = 0.0;
    for w in line.windows(2) {
        let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
        let len = dx.hypot(dy);
        if len == 0.0 {
            continue;
        }
        let a = geo.world_to_pixel(w[0][0], w[0][1]);
        let b = geo.world_to_pixel(w[1][0], w[1][1]);
        let mut cuts = vec![0.0, 1.0];
        for (p, q) in [(a.0, b.0), (a.1, b.1)] {
            let (lo, hi) = (p.min(q), p.max(q));
            let mut k = lo.floor() + 1.0;
            while k < hi {
                cuts.push((k - p) / (q - p));
                k += 1.0;
            }
        }
        cuts.sort_by(f64::total_cmp);
        for c in cuts.windows(2) {
            if c[1] - c[0] < 1e-12 {
                continue;
            }
            let m = 0.5 * (c[0] + c[1]);
            let (i, j) = (a.0 + m * (b.0 - a.0), a.1 + m * (b.1 - a.1));
            let inside = i >= 0.0 && j >= 0.0 && i < nx as f64 && j < ny as f64;
            out.push(Piece {
                from: start + c[0] * len,
                to: start + c[1] * len,
                cell: inside.then(|| j as usize * nx + i as usize),
                dir: [dx / len, dy / len],
            });
        }
        start += len;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// Instante guardado.
    Frame(usize),
    /// Máximo de cada celda, que no ocurre a la vez en todas.
    Max,
}

/// Valores por tramo. `NaN` fuera del dominio.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub pieces: Vec<Piece>,
    /// Cota del fondo (m).
    pub bed: Vec<f64>,
    pub depth: Vec<f64>,
    pub speed: Vec<f64>,
}

impl Profile {
    /// Cota del agua donde hay al menos `min` de tirante.
    pub fn level(&self, k: usize, min: f64) -> Option<f64> {
        (self.depth[k] >= min).then(|| self.bed[k] + self.depth[k])
    }

    pub fn length(&self) -> f64 {
        self.pieces.last().map_or(0.0, |p| p.to)
    }
}

fn need(line: &[[f64; 2]]) -> HsResult<()> {
    if line.windows(2).any(|w| w[0] != w[1]) {
        Ok(())
    } else {
        Err(HsError::InvalidInput(
            "la línea necesita al menos dos puntos distintos".into(),
        ))
    }
}

/// Fondo, tirante y velocidad bajo la línea, en el CRS de la corrida.
pub fn profile(run: &Run, line: &[[f64; 2]], when: When) -> HsResult<Profile> {
    let bed = load_scene(&run.dir)?.bed;
    match when {
        When::Max => {
            let depth = run.load(Field::MaxDepth)?;
            let speed = run.load(Field::MaxSpeed)?;
            sample(&bed, [depth.width, depth.height], line, |c| {
                [depth.data[c] as f64, speed.data[c] as f64]
            })
        }
        When::Frame(k) => {
            if k >= run.summary.times.len() {
                return Err(HsError::InvalidInput(format!(
                    "la corrida no tiene el instante {k}"
                )));
            }
            profile_at(&bed, &run.frames().load(k)?, line)
        }
    }
}

/// Lo mismo con el fondo y el instante ya leídos.
pub fn profile_at(bed: &Raster, s: &Snapshot, line: &[[f64; 2]]) -> HsResult<Profile> {
    sample(bed, [s.width, s.height], line, |c| {
        let [h, u, v, _] = s.cells[c].map(f64::from);
        // Tirante negativo: fuera del dominio.
        if h < 0.0 {
            [f64::NAN; 2]
        } else {
            [h, u.hypot(v)]
        }
    })
}

/// `at` da tirante y velocidad de una celda.
fn sample(
    bed: &Raster,
    size: [usize; 2],
    line: &[[f64; 2]],
    at: impl Fn(usize) -> [f64; 2],
) -> HsResult<Profile> {
    need(line)?;
    if size != [bed.width, bed.height] {
        return Err(HsError::CorruptProject(
            "los mapas de la corrida no tienen el mismo tamaño".into(),
        ));
    }
    let pieces = pieces(line, &bed.geo, bed.width, bed.height);
    let (mut z, mut depth, mut speed) = (Vec::new(), Vec::new(), Vec::new());
    for p in &pieces {
        let [h, v] = p.cell.map_or([f64::NAN; 2], &at);
        z.push(p.cell.map_or(f64::NAN, |c| bed.data[c] as f64));
        depth.push(h);
        speed.push(v);
    }
    Ok(Profile {
        pieces,
        bed: z,
        depth,
        speed,
    })
}

/// Caudal (m³/s) que cruza la línea en cada instante guardado, positivo de
/// izquierda a derecha según se la recorre. Se calcula con el tirante y la
/// velocidad guardados de cada celda: es una estimación, no el flujo que integró
/// el solver, y no incluye el que va por la red.
pub fn discharge(run: &Run, line: &[[f64; 2]]) -> HsResult<Vec<(f64, f64)>> {
    need(line)?;
    let frames = run.frames();
    let geo = run.load(Field::MaxDepth)?;
    let pieces = pieces(line, &geo.geo, geo.width, geo.height);
    if pieces.iter().all(|p| p.cell.is_none()) {
        return Err(HsError::InvalidInput(
            "la línea queda fuera del modelo".into(),
        ));
    }
    frames
        .times
        .iter()
        .enumerate()
        .map(|(k, t)| {
            let s = frames.load(k)?;
            let q = pieces
                .iter()
                .filter_map(|p| {
                    let [h, u, v, _] = s.cells[p.cell?].map(f64::from);
                    // Normal hacia la derecha: (dy, −dx).
                    (h > 0.0).then(|| h * (u * p.dir[1] - v * p.dir[0]) * (p.to - p.from))
                })
                .sum();
            Ok((*t, q))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_at_every_cell_it_crosses() {
        let g = GeoTransform::north_up(100.0, 50.0, 10.0);
        // De la celda (0, 0) a la (2, 1), saliendo por la izquierda.
        let p = pieces(&[[95.0, 45.0], [125.0, 45.0], [125.0, 35.0]], &g, 3, 2);
        let cells: Vec<_> = p.iter().map(|p| p.cell).collect();
        assert_eq!(cells, [None, Some(0), Some(1), Some(2), Some(2), Some(5)]);
        assert_eq!(p[1].from, 5.0);
        assert!((p[5].to - 40.0).abs() < 1e-12);
        assert!(p.windows(2).all(|w| (w[0].to - w[1].from).abs() < 1e-9));
        assert_eq!(p[5].dir, [0.0, -1.0]);
    }

    #[test]
    fn a_diagonal_keeps_its_length() {
        let g = GeoTransform::north_up(0.0, 10.0, 1.0);
        let p = pieces(&[[0.3, 0.2], [9.1, 8.7]], &g, 10, 10);
        let sum: f64 = p.iter().map(|p| p.to - p.from).sum();
        assert!((sum - 8.8f64.hypot(8.5)).abs() < 1e-9);
        assert!(p.iter().all(|p| p.cell.is_some()));
    }
}
