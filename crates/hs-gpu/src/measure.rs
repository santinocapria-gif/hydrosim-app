//! Cuánto más rápida es la placa de video en esta computadora, y si calcula lo
//! mismo. De eso depende usarla (ADR-008).

use crate::Device;
use hs_core::HsResult;
use hs_mesh::Grid;
use hs_model::hydrology::InfiltrationModel;
use hs_surface::{Params, Solver, SurfaceMaterial};
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// Ventaja desde la que conviene usar la placa.
pub const MIN_GAIN: f64 = 5.0;
/// Lados de las mallas de prueba: donde el reparto del trabajo pesa y la de la
/// ADR-008, de un millón de celdas.
pub const TEST_SIDES: [usize; 2] = [250, 1000];
/// Diferencia media de tirante admitida entre las dos (m).
const AGREEMENT: f64 = 1e-3;
/// Duración de cada medición (s).
const LONG_ENOUGH: f64 = 4.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    pub device: String,
    /// Emulador: no es una placa.
    pub software: bool,
    pub cells: usize,
    /// Millones de celdas por paso y por segundo.
    pub cpu: f64,
    pub gpu: f64,
    /// Diferencia de tirante después de los mismos segundos simulados (m):
    /// media cuadrática y máxima.
    pub difference: [f64; 2],
    /// Volumen creado o perdido por la placa, sobre el total.
    pub volume_error: f64,
}

impl Measure {
    pub fn gain(&self) -> f64 {
        self.gpu / self.cpu
    }

    pub fn agrees(&self) -> bool {
        self.difference[0] < AGREEMENT && self.volume_error.abs() < 1e-9
    }

    /// Cumple los dos criterios de la ADR-008.
    pub fn worthwhile(&self) -> bool {
        !self.software && self.agrees() && self.gain() >= MIN_GAIN
    }
}

/// Mide con una malla de `side` × `side`: agua que baja y se acumula en un
/// terreno ondulado, con partes secas.
pub fn measure(side: usize) -> HsResult<Measure> {
    let device = Device::open()?;
    let g = Grid::rectangular(side, side, 2.0, 0.03, |x, y| {
        0.005 * x + 0.3 * (0.05 * x).sin() * (0.07 * y).cos()
    });
    let m = SurfaceMaterial {
        infiltration: InfiltrationModel::Impervious,
        depression_m: 0.0,
    };
    let make = || -> HsResult<Solver> {
        let mut s = Solver::new(&g, Params::default(), vec![], vec![m], None)?;
        // Tres de cada cuatro franjas de 50 m, mojadas.
        let wet = |c: usize| !(c / side / 25).is_multiple_of(4);
        s.set_state(|c| [if wet(c) { 0.5 } else { 0.0 }, 0.0, 0.0]);
        Ok(s)
    };
    let (name, software) = (device.name().to_string(), device.is_software());
    let mut cpu = make()?;
    let mut gpu = make()?;
    gpu.accelerate(|setup| Ok(Box::new(device.solver(setup)?)))?;

    let clock = Instant::now();
    while clock.elapsed().as_secs_f64() < LONG_ENOUGH {
        cpu.step(f64::INFINITY);
    }
    let cpu_s = clock.elapsed().as_secs_f64();
    let end = cpu.time();
    // El primer paso incluye la compilación del programa de la placa.
    gpu.step(f64::INFINITY);
    let first = gpu.diagnostics().steps;
    let clock = Instant::now();
    gpu.advance_to(end, |_| ())?;
    let mut gpu_s = clock.elapsed().as_secs_f64();
    let (mut sum, mut top) = (0.0, 0.0f64);
    for c in 0..g.len() {
        let d = (cpu.depth(c) - gpu.depth(c)).abs();
        sum += d * d;
        top = top.max(d);
    }
    // En una placa rápida lo anterior dura demasiado poco para medirlo.
    let clock = Instant::now();
    let mut t = end;
    while gpu_s + clock.elapsed().as_secs_f64() < LONG_ENOUGH {
        t += end;
        gpu.advance_to(t, |_| ())?;
    }
    gpu_s += clock.elapsed().as_secs_f64();
    let rate = |steps: u64, s: f64| steps as f64 * g.len() as f64 / s / 1e6;
    Ok(Measure {
        device: name,
        software,
        cells: g.len(),
        cpu: rate(cpu.diagnostics().steps, cpu_s),
        gpu: rate(gpu.diagnostics().steps - first, gpu_s),
        difference: [(sum / g.len() as f64).sqrt(), top],
        volume_error: gpu.ledger().relative_error(gpu.storage()),
    })
}
