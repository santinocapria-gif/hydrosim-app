//! El solver con los pasos hidráulicos en una placa de video.
//!
//! El estado vive en la placa. Acá queda una copia, al día después de
//! [`Solver::sync`]; las celdas vigiladas lo están después de cada paso.

use crate::Boundary;
use crate::accel::*;
use crate::solver::Solver;
use hs_core::{HsError, HsResult, MassTerm, NeumaierSum};

pub(crate) struct Accelerated {
    device: Box<dyn Accelerator>,
    /// Posición en la lista de vigiladas, por celda.
    slot: Vec<Option<u32>>,
    watched: Vec<usize>,
    /// La placa avanzó desde la última copia.
    stale: bool,
    /// Unidades llovidas e infiltradas hasta la última copia.
    counted: [u64; 2],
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
        if self.source_time > 0.0 {
            return Err(HsError::InvalidInput(
                "la placa de video tiene que calcular desde el comienzo".into(),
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
            material: &self.g.material,
            materials: &self.materials,
            rain_factor: &self.g.rain_factor,
            params: self.p,
            boundaries: &self.boundaries,
            edges: &edges,
        })?;
        self.accel = Some(Accelerated {
            device,
            slot: vec![None; self.g.len()],
            watched: Vec::new(),
            stale: false,
            counted: [0; 2],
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

    /// Lleva el agua a unidades enteras. Lo que sobra de cada celda,
    /// menos de una décima de micrón, se cuenta aparte.
    fn quantize(&mut self) -> (Vec<u32>, Vec<u32>) {
        let mut rest = NeumaierSum::default();
        let mut whole = |v: &mut f64| {
            let units = (*v / UNIT).floor().min(DEEPEST / UNIT);
            rest.add(*v - units * UNIT);
            *v = units * UNIT;
            units as u32
        };
        let cells = self.u.iter_mut().zip(&mut self.retained);
        let out = cells.map(|(u, r)| (whole(&mut u.h), whole(r))).unzip();
        self.unresolved_m3 += rest.value() * self.g.fine_area();
        out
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
        a.counted = [0; 2];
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

    /// Una ventana de a lo sumo `limit` segundos, sin quiebres en los bordes ni
    /// en la lluvia. Con `single`, un solo paso.
    pub(crate) fn accelerated(&mut self, limit: f64, single: bool) -> f64 {
        // Un resto menor que esto es redondeo.
        const SLIVER: f64 = 1e-6;
        // El tiempo dentro de la ventana se lleva en f32.
        const LONGEST: f64 = 64.0;
        // Un número entero de tramos de fuentes: el último paso no se recorta.
        let spans = (LONGEST / self.p.source_dt).floor().max(1.0);
        let mut seconds = limit.min(LONGEST).min(spans * self.p.source_dt);
        for b in &self.boundaries {
            let (Boundary::Discharge(s) | Boundary::Stage(s)) = b else {
                continue;
            };
            let k = s.points.partition_point(|p| p.0 <= self.time + SLIVER);
            if let Some(p) = s.points.get(k) {
                seconds = seconds.min(p.0 - self.time);
            }
        }
        // El nivel que reparte un caudal no varía linealmente con él: la ventana
        // se vuelve a empezar seguido.
        let varies = self.boundaries.iter().any(
            |b| matches!(b, Boundary::Discharge(q) if q.at(self.time) != q.at(self.time + seconds)),
        );
        let pause = match (single, varies) {
            (true, _) => 0.0,
            (_, true) => self.p.source_dt.min(seconds),
            _ => seconds,
        };
        let mut sources = None;
        if let Some(h) = &self.rain {
            let k = h.edges_s.partition_point(|t| *t <= self.time + SLIVER);
            if let Some(t) = h.edges_s.get(k) {
                seconds = seconds.min(t - self.time);
            }
        }
        let fallen = |a: f64, b: f64| self.rain.as_ref().map_or(0.0, |h| h.depth_between(a, b));
        let carry = fallen(self.source_time, self.time);
        let rate = fallen(self.time, self.time + seconds) / seconds;
        if carry > 0.0 || rate > 0.0 || self.soaks() {
            sources = Some(Sources {
                every: self.p.source_dt,
                since: self.time - self.source_time,
                carry,
                rate,
            });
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
                pause,
                sources,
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
        if let Some(t) = did.soaked {
            self.source_time = self.time + t;
        }
        self.time += did.seconds;
        self.apply_due_sources();
        did.seconds
    }

    /// Lluvia e infiltración en la placa. Sus volúmenes se cuentan al
    /// sincronizar.
    pub(crate) fn accelerated_sources(&mut self, seconds: f64, rain: f64) {
        let Some(a) = &mut self.accel else { return };
        if a.failure.is_some() {
            return;
        }
        a.stale = true;
        let r = a.device.sources(seconds, rain);
        a.check(r);
        if a.failure.is_none() {
            for (c, h) in a.watched.iter().zip(a.device.watched()) {
                self.u[*c].h = f64::from(*h) * UNIT;
            }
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
        if a.failure.is_some() {
            return;
        }
        for ((u, h), q) in self.u.iter_mut().zip(&s.depth).zip(&s.discharge) {
            u.h = f64::from(*h) * UNIT;
            (u.qx, u.qy) = (q[0].into(), q[1].into());
        }
        for (r, units) in self.retained.iter_mut().zip(&s.retained) {
            *r = f64::from(*units) * UNIT;
        }
        let mut total = [0u64; 2];
        for v in &s.sources {
            total[0] += u64::from(v[0]);
            total[1] += u64::from(v[1]);
        }
        let new = [total[0] - a.counted[0], total[1] - a.counted[1]];
        a.counted = total;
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
        self.ledger
            .record(MassTerm::Precipitation, new[0] as f64 * cell);
        self.ledger
            .record(MassTerm::Infiltration, new[1] as f64 * cell);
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
