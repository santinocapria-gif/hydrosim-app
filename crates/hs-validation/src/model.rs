//! Corrida de un caso de superficie con consulta en puntos.

use crate::series::Series;
use hs_core::HsResult;
use hs_mesh::Grid;
use hs_model::hydrology::InfiltrationModel;
use hs_surface::{Boundary, Params, Solver, SurfaceMaterial};

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Tirante desde el que un punto cuenta como mojado (m).
pub const WET: f64 = 1e-3;

pub fn impervious() -> SurfaceMaterial {
    SurfaceMaterial {
        infiltration: InfiltrationModel::Impervious,
        depression_m: 0.0,
    }
}

static GPU: AtomicBool = AtomicBool::new(false);
static RUNS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// Pide que los pasos hidráulicos se hagan en la placa de video, o en su
/// emulador, cuando sabe hacerlos: ADR-008 exige que concuerde en la batería.
pub fn use_gpu(on: bool) {
    GPU.store(on, Ordering::Relaxed);
}

/// Corridas hechas en la CPU y en la placa de video.
pub fn runs() -> [usize; 2] {
    [0, 1].map(|k| RUNS[k].load(Ordering::Relaxed))
}

/// Pasa el solver a la placa de video si se pidió. Lo que no sabe hacer (primer
/// orden, inercial local, celdas de distinto tamaño) queda en la CPU.
pub fn place(s: &mut Solver) {
    let on =
        GPU.load(Ordering::Relaxed) && hs_gpu::Device::open().and_then(|d| d.accelerate(s)).is_ok();
    RUNS[usize::from(on)].fetch_add(1, Ordering::Relaxed);
}

/// Sin lluvia ni infiltración: todos los materiales son impermeables.
pub fn solver(g: &Grid, p: Params, b: Vec<Boundary>) -> HsResult<Solver> {
    let materials = g.material.iter().max().map_or(1, |m| *m as usize + 1);
    let mut s = Solver::new(g, p, b, vec![impervious(); materials], None)?;
    place(&mut s);
    Ok(s)
}

/// Lo que se registró en un punto.
#[derive(Debug, Clone, Default)]
pub struct Probe {
    /// Terreno de la celda (m).
    pub bed: f64,
    pub level: Series,
    pub depth: Series,
    pub speed: Series,
}

/// Avanza hasta `t_end` y registra los puntos cada `every` segundos.
/// Los puntos que caen en una celda sin agua posible dan `None`.
pub fn run(s: &mut Solver, points: &[[f64; 2]], t_end: f64, every: f64) -> Vec<Option<Probe>> {
    let cells: Vec<Option<usize>> = points
        .iter()
        .map(|p| s.grid().cell_near(*p, 0.0).filter(|c| s.grid().active[*c]))
        .collect();
    let mut out: Vec<Option<Probe>> = cells
        .iter()
        .map(|c| {
            c.map(|c| Probe {
                bed: s.bed(c),
                ..Default::default()
            })
        })
        .collect();
    let n = (t_end / every).round() as usize;
    for k in 0..=n {
        let t = k as f64 * every;
        s.run_until(t);
        for (c, p) in cells.iter().zip(&mut out) {
            let (Some(c), Some(p)) = (c, p) else { continue };
            let h = s.depth(*c);
            p.level.push(t, (h >= WET).then(|| s.bed(*c) + h));
            p.depth.push(t, Some(h));
            p.speed.push(t, Some(s.speed(*c)));
        }
    }
    out
}

pub fn mass_error(s: &Solver) -> f64 {
    s.ledger().relative_error(s.storage()).abs()
}
