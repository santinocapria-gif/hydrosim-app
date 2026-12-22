//! Ecuación inercial local: sin aceleración convectiva.
//!
//! Bates, Horritt y Fewtrell (2010), J. Hydrol. 387; promedio espacial de
//! de Almeida et al. (2012), Water Resour. Res. 48. Es una aproximación para
//! flujo lento: no representa resaltos ni régimen supercrítico.
//!
//! El caudal vive en las caras y se guarda de un paso al siguiente en
//! `Flux::mass`; `Flux::tangential` lleva la velocidad en la cara, para
//! informar la de la celda.

use crate::flux::Flux;
use crate::solver::{Cell, G, Region, Solver, critical_q, norm, rows_per_task};
use hs_model::surface::BoundaryCondition as Boundary;
use rayon::prelude::*;

/// Peso del caudal propio frente al de las caras vecinas.
const THETA: f64 = 0.8;
/// Número de Courant, sobre la celeridad sola. El 0,7 de Bates et al. (2010)
/// vale sin promedio espacial: en dos dimensiones y con él, la perturbación de
/// celda por medio crece desde √(`THETA`/2) = 0,632.
pub(crate) const COURANT: f64 = 0.6;

/// Caudales del paso anterior.
#[derive(Debug, Default)]
pub(crate) struct Previous {
    x: Vec<f64>,
    y: Vec<f64>,
}

/// Lo que define el caudal nuevo en una cara.
struct Face {
    /// Caudal anterior, promediado con el de las caras vecinas (m²/s).
    mean: f64,
    /// Módulo del caudal, con la componente transversal.
    size: f64,
    /// Tirante por el que pasa el agua (m).
    h: f64,
    /// Desnivel de la superficie hacia adelante (m).
    rise: f64,
    manning: f64,
}

/// Caudal al final del paso. La fricción es implícita. No pasa de régimen
/// crítico: la ecuación no vale más allá.
fn advance(f: &Face, dt: f64, dx: f64) -> f64 {
    let push = f.mean - G * f.h * dt * f.rise / dx;
    let drag = 1.0 + G * dt * f.manning * f.manning * f.size / (f.h * f.h * f.h.cbrt());
    let top = critical_q(f.h);
    (push / drag).clamp(-top, top)
}

fn flux(q: f64, h: f64) -> Flux {
    Flux {
        mass: q,
        tangential: if h > 0.0 { q / h } else { 0.0 },
        ..Default::default()
    }
}

impl Solver {
    pub(crate) fn advance_inertial(&mut self, dt: f64, t: f64) {
        self.inertial_faces(dt);
        self.inertial_edges(dt, t);
        self.limit_outflow(dt);
        self.record_edges(dt);
        self.inertial_update(dt);
    }

    fn inertial_faces(&mut self, dt: f64) {
        self.previous.x.clear();
        self.previous.y.clear();
        self.previous.x.extend(self.fx.iter().map(|f| f.mass));
        self.previous.y.extend(self.fy.iter().map(|f| f.mass));
        let (g, u, h_dry) = (&self.g, &self.u, self.p.h_dry);
        let (qx, qy) = (&self.previous.x, &self.previous.y);
        let (nx, ny, dx) = (g.nx, g.ny, g.dx);
        let rows = rows_per_task(nx);
        let spans = &self.region.faces;
        let face = |a: usize, b: usize, q: f64, sides: f64, across: f64| {
            let (wa, wb) = (g.z[a] + u[a].h, g.z[b] + u[b].h);
            let h = wa.max(wb) - g.z[a].max(g.z[b]);
            if h < h_dry {
                return Flux::default();
            }
            let f = Face {
                mean: THETA * q + 0.5 * (1.0 - THETA) * sides,
                size: norm(q, across),
                h,
                rise: wb - wa,
                manning: 0.5 * (g.manning[a] + g.manning[b]),
            };
            let q = advance(&f, dt, dx);
            // El agua por debajo del umbral seco no se mueve.
            if u[if q > 0.0 { a } else { b }].h < h_dry {
                return Flux::default();
            }
            flux(q, h)
        };
        self.fx
            .par_chunks_mut(nx + 1)
            .enumerate()
            .with_min_len(rows)
            .for_each(|(j, row)| {
                for i in spans[j].faces().filter(|i| (1..nx).contains(i)) {
                    let f = &mut row[i];
                    let b = j * nx + i;
                    let a = b - 1;
                    if !(g.active[a] && g.active[b]) {
                        continue;
                    }
                    let k = j * (nx + 1) + i;
                    let across = 0.25 * (qy[a] + qy[b] + qy[a + nx] + qy[b + nx]);
                    *f = face(a, b, qx[k], qx[k - 1] + qx[k + 1], across);
                }
            });
        self.fy
            .par_chunks_mut(nx)
            .enumerate()
            .with_min_len(rows)
            .for_each(|(j, row)| {
                if j == 0 || j == ny {
                    return;
                }
                for i in Region::between(spans, j).cells() {
                    let f = &mut row[i];
                    let b = j * nx + i;
                    let a = b - nx;
                    if !(g.active[a] && g.active[b]) {
                        continue;
                    }
                    let (ka, kb) = ((j - 1) * (nx + 1) + i, j * (nx + 1) + i);
                    let across = 0.25 * (qx[ka] + qx[ka + 1] + qx[kb] + qx[kb + 1]);
                    *f = face(a, b, qy[b], qy[b - nx] + qy[b + nx], across);
                }
            });
    }

    fn inertial_edges(&mut self, dt: f64, t: f64) {
        for (k, b) in self.boundaries.iter().enumerate() {
            let e = &self.edges[k];
            if e.is_empty() {
                continue;
            }
            let inflow = match b {
                Boundary::Discharge(q) => self.inflow_share(e, q.at(t)),
                _ => (0.0, 0.0),
            };
            let outflow = match b {
                Boundary::Rating(curve) => {
                    let (share, above) = self.rating_share(e, curve);
                    self.diag.above_curve_m = self.diag.above_curve_m.max(above);
                    share
                }
                _ => 0.0,
            };
            for f in e {
                let (at, x_axis, sign) = self.locate(f);
                let c = f.cell;
                let (z, h, n) = (self.g.z[c], self.u[c].h, self.g.manning[c]);
                let dry = h < self.p.h_dry;
                let out = outflow * self.conveyance(c);
                let faces = if x_axis { &mut self.fx } else { &mut self.fy };
                let old = sign * faces[at].mass;
                let (q, h) = match b {
                    Boundary::Discharge(_) => (
                        -critical_q(inflow.0 - z) * inflow.1,
                        (inflow.0 - z).max(h).max(0.0),
                    ),
                    Boundary::Stage(level) => {
                        let level = level.at(t) - self.datum;
                        let depth = level.max(z + h) - z;
                        if depth < self.p.h_dry {
                            (0.0, 0.0)
                        } else {
                            let f = Face {
                                mean: old,
                                size: old.abs(),
                                h: depth,
                                rise: level - (z + h),
                                manning: n,
                            };
                            let q = advance(&f, dt, self.g.dx);
                            (if dry { q.min(0.0) } else { q }, depth)
                        }
                    }
                    _ if dry => (0.0, 0.0),
                    // La energía de la celda, en régimen crítico en el borde.
                    Boundary::FreeFall => (critical_q(2.0 / 3.0 * h), 2.0 / 3.0 * h),
                    Boundary::NormalDepth { slope } => {
                        (h * h.powf(2.0 / 3.0) * slope.sqrt() / n, h)
                    }
                    Boundary::Rating(_) => (out, h),
                };
                faces[at] = flux(sign * q, h);
            }
        }
    }

    fn inertial_update(&mut self, dt: f64) {
        let g = &self.g;
        let nx = g.nx;
        let rows = rows_per_task(nx);
        let k = dt / g.dx;
        let (fx, fy, h_dry) = (&self.fx, &self.fy, self.p.h_dry);
        let spans = &self.region.cells;
        let clipped: Vec<f64> = self
            .u
            .par_chunks_mut(nx)
            .enumerate()
            .with_min_len(rows)
            .map(|(j, row)| {
                let mut clipped = 0.0;
                for i in spans[j].cells() {
                    let u = &mut row[i];
                    let c = j * nx + i;
                    if !g.active[c] {
                        continue;
                    }
                    let x = j * (nx + 1) + i;
                    let (w, e, n, s) = (&fx[x], &fx[x + 1], &fy[c], &fy[c + nx]);
                    let mut h = u.h - k * ((e.mass - w.mass) + (s.mass - n.mass));
                    if h < 0.0 {
                        clipped -= h;
                        h = 0.0;
                    }
                    let moving = if h < h_dry { 0.0 } else { h };
                    *u = Cell {
                        h,
                        qx: 0.5 * moving * (w.tangential + e.tangential),
                        qy: 0.5 * moving * (n.tangential + s.tangential),
                    };
                }
                clipped
            })
            .collect();
        self.diag.clipped_m3 += clipped.iter().sum::<f64>() * g.fine_area();
    }
}
