//! El solver con los pasos hidráulicos en una placa de video.
//!
//! El estado vive en la placa. Acá queda una copia, al día después de
//! [`Solver::sync`]; las celdas vigiladas lo están después de cada paso.

use crate::Boundary;
use crate::accel::*;
use crate::solver::Solver;
use hs_core::{HsError, HsResult, MassTerm};
use rayon::prelude::*;

pub(crate) struct Accelerated {
    device: Box<dyn Accelerator>,
    /// Posición en la lista de vigiladas, por celda.
    slot: Vec<Option<u32>>,
    watched: Vec<usize>,
    /// La placa avanzó desde la última copia.
    stale: bool,
    /// Primer error. Desde ahí el estado no vale.
    failure: Option<String>,
}

impl Accelerated {
    /// Cambia el tirante de una celda. Devuelve el que quedó.
    pub(crate) fn set_depth(&mut self, c: usize, h: f64) -> f64 {
        let units = (h / UNIT).round();
        self.device.set_depth(c, units as u32);
        units * UNIT
    }

    fn check<T: Default>(&mut self, r: HsResult<T>) -> T {
        r.unwrap_or_else(|e| {
            self.failure.get_or_insert(e.to_string());
            T::default()
        })
    }
}

impl Solver {
    /// Pasa los pasos hidráulicos a un acelerador, para siempre. Si `build`
    /// falla, el solver queda como estaba.
    pub fn accelerate(
        &mut self,
        build: impl FnOnce(&Setup) -> HsResult<Box<dyn Accelerator>>,
    ) -> HsResult<()> {
        if self.links.is_some() {
            return Err(HsError::InvalidInput(
                "la placa de video sólo calcula mallas con todas las celdas iguales".into(),
            ));
        }
        let mut edges = Vec::new();
        for (boundary, faces) in self.edges.iter().enumerate() {
            for f in faces {
                let (_, x_axis, sign) = self.locate(f);
                edges.push(AccelEdge {
                    cell: f.cell,
                    boundary,
                    x_axis,
                    forward: sign > 0.0,
                });
            }
        }
        let device = build(&Setup {
            nx: self.g.nx,
            ny: self.g.ny,
            dx: self.g.dx,
            bed: &self.g.z,
            datum: self.datum,
            active: &self.g.active,
            manning: &self.g.manning,
            params: self.p,
            boundaries: &self.boundaries,
            edges: &edges,
        })?;
        self.accel = Some(Accelerated {
            device,
            slot: vec![None; self.g.len()],
            watched: Vec::new(),
            stale: false,
            failure: None,
        });
        self.drop_scratch();
        self.reload();
        self.health()
    }

    /// Nombre del dispositivo, si los pasos no se hacen en la CPU.
    pub fn device(&self) -> Option<&str> {
        self.accel.as_ref().map(|a| a.device.device())
    }

    /// Error del acelerador, si hubo. El solver sigue contando el tiempo pero
    /// sus resultados no valen.
    pub fn health(&self) -> HsResult<()> {
        match self.accel.as_ref().and_then(|a| a.failure.as_ref()) {
            Some(e) => Err(HsError::Engine(e.clone())),
            None => Ok(()),
        }
    }

    /// Celdas cuyo tirante se va a leer o cambiar entre pasos. Con las demás
    /// también se puede, pero cada vez hay que traer todo el estado.
    pub fn watch(&mut self, cells: &[usize]) {
        let Some(a) = &mut self.accel else { return };
        a.slot.fill(None);
        a.watched.clear();
        for c in cells {
            if a.slot[*c].is_none() {
                a.slot[*c] = Some(a.watched.len() as u32);
                a.watched.push(*c);
            }
        }
        let r = a.device.watch(&a.watched);
        a.check(r);
    }

    /// Lleva el agua a unidades enteras. Lo que sobra de cada celda, menos de
    /// una décima de micrón, queda en la lámina retenida.
    fn quantize(&mut self) -> (Vec<u32>, Vec<f32>) {
        self.u
            .par_iter_mut()
            .zip(&mut self.retained)
            .map(|(u, r)| {
                let units = (u.h / UNIT).floor().min(DEEPEST / UNIT);
                *r += u.h - units * UNIT;
                u.h = units * UNIT;
                (units as u32, *r as f32)
            })
            .unzip()
    }

    /// Manda a la placa todo el estado de acá.
    pub(crate) fn reload(&mut self) {
        if self.accel.is_none() {
            return;
        }
        let deep = self.u.iter().any(|u| u.h > DEEPEST);
        let (depth, retained) = self.quantize();
        let discharge = self.u.iter().map(|u| [u.qx as f32, u.qy as f32]).collect();
        let Some(a) = &mut self.accel else { return };
        a.stale = false;
        let r = if deep {
            Err(HsError::InvalidInput(format!(
                "la placa de video no admite más de {DEEPEST} m de agua"
            )))
        } else {
            a.device.load(&AccelState {
                depth,
                discharge,
                retained,
            })
        };
        a.check(r);
    }

    /// Deja al día el tirante de una celda antes de cambiarlo.
    pub(crate) fn refresh(&mut self, c: usize) {
        if self
            .accel
            .as_ref()
            .is_some_and(|a| a.stale && a.slot[c].is_none())
        {
            self.sync();
        }
    }

    /// Una ventana de a lo sumo `limit` segundos, sin quiebres en los bordes,
    /// que termina cuando toca aplicar las fuentes. Con `single`, un solo paso.
    pub(crate) fn accelerated(&mut self, limit: f64, single: bool) -> f64 {
        // Un resto menor que esto es redondeo.
        const SLIVER: f64 = 1e-6;
        // El tiempo dentro de la ventana se lleva en f32.
        const LONGEST: f64 = 64.0;
        let due = self.source_time + self.p.source_dt * (1.0 - 1e-9) - self.time;
        let mut seconds = limit.min(LONGEST);
        for b in &self.boundaries {
            let (Boundary::Discharge(s) | Boundary::Stage(s)) = b else {
                continue;
            };
            let k = s.points.partition_point(|p| p.0 <= self.time + SLIVER);
            if let Some(p) = s.points.get(k) {
                seconds = seconds.min(p.0 - self.time);
            }
        }
        let ends = [self.time, self.time + seconds];
        let mut edge_depth = [0.0f64; 2];
        let forcing: Vec<Forcing> = self
            .boundaries
            .iter()
            .zip(&self.edges)
            .map(|(b, e)| {
                let f = match b {
                    Boundary::Discharge(q) if !e.is_empty() => {
                        let q = ends.map(|t| q.at(t));
                        Forcing {
                            level: q.map(|q| self.critical_level(e, q)),
                            discharge: q,
                        }
                    }
                    Boundary::Stage(h) => Forcing {
                        level: ends.map(|t| h.at(t) - self.datum),
                        ..Default::default()
                    },
                    _ => return Forcing::default(),
                };
                for c in e {
                    for (d, level) in edge_depth.iter_mut().zip(f.level) {
                        *d = d.max(level - self.g.z[c.cell]);
                    }
                }
                f
            })
            .collect();
        let Some(a) = &mut self.accel else {
            return 0.0;
        };
        let r = if a.failure.is_some() {
            Ok(Advance::default())
        } else {
            a.stale = true;
            a.device.advance(&Window {
                start: self.time,
                seconds,
                pause: if single { 0.0 } else { due.max(0.0) },
                edge_depth,
                forcing: &forcing,
            })
        };
        let did = a.check(r);
        if a.failure.is_some() {
            // Nada de lo que sigue vale: sólo se evita un ciclo sin fin.
            self.time += limit;
            return limit;
        }
        for (c, h) in a.watched.iter().zip(a.device.watched()) {
            self.u[*c].h = f64::from(*h) * UNIT;
        }
        let d = &mut self.diag;
        d.steps += did.steps;
        d.dt = did.dt;
        d.dt_min = d.dt_min.min(did.dt_min);
        d.max_froude = d.max_froude.max(did.max_froude);
        d.drained += did.drained;
        d.clipped_m3 += did.clipped as f64 * UNIT * self.g.fine_area();
        d.above_curve_m = d.above_curve_m.max(did.above_curve);
        self.time += did.seconds;
        self.apply_due_sources();
        did.seconds
    }

    /// Trae los tirantes antes de aplicar lluvia e infiltración.
    pub(crate) fn pull_depths(&mut self) {
        let Some(a) = &mut self.accel else { return };
        let r = a.device.depths();
        let depth = a.check(r);
        self.u
            .par_iter_mut()
            .zip(&depth)
            .for_each(|(u, h)| u.h = f64::from(*h) * UNIT);
    }

    pub(crate) fn push_depths(&mut self) {
        if self.accel.is_none() {
            return;
        }
        let (depth, retained) = self.quantize();
        if let Some(a) = &mut self.accel {
            let r = a.device.set_depths(&depth, &retained);
            a.check(r);
            // Los máximos y los caudales de acá siguen atrasados.
            a.stale = true;
        }
    }

    /// Deja al día lo que se lee de este solver: estado, máximos y volúmenes.
    /// En la CPU siempre lo está.
    pub fn sync(&mut self) {
        let Some(a) = &mut self.accel else { return };
        if !a.stale || a.failure.is_some() {
            return;
        }
        a.stale = false;
        let r = a.device.snapshot();
        let s = a.check(r);
        for ((u, h), q) in self.u.iter_mut().zip(&s.depth).zip(&s.discharge) {
            u.h = f64::from(*h) * UNIT;
            (u.qx, u.qy) = (q[0].into(), q[1].into());
        }
        let x = &mut self.extremes;
        for (c, p) in s.peaks.iter().enumerate() {
            let [depth, speed, depth_speed, arrival, froude] = p.map(f64::from);
            x.depth[c] = depth;
            x.speed[c] = speed;
            x.depth_speed[c] = depth_speed;
            x.arrival[c] = if arrival < 0.0 { f64::NAN } else { arrival };
            x.froude[c] = froude;
        }
        let cell = UNIT * self.g.fine_area();
        let mut faces = s.edges.iter();
        for (b, e) in self.edges.iter().enumerate() {
            let mut sums = [0u64; 2];
            for v in faces.by_ref().take(e.len()) {
                sums[0] += v[0];
                sums[1] += v[1];
            }
            let terms = [MassTerm::BoundaryInflow, MassTerm::BoundaryOutflow];
            for (k, term) in terms.into_iter().enumerate() {
                let v = sums[k] as f64 * cell;
                self.edge_volumes[b][k].add(v);
                self.ledger.record(term, v);
            }
        }
    }
}
