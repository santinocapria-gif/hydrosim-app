//! Integración en el tiempo, fuentes y balance.

use crate::accelerated::Accelerated;
use crate::blocks::Links;
use crate::flux::{self, Flux, State};
use crate::inertial;
use hs_core::{HsError, HsResult, MassLedger, MassTerm, NeumaierSum};
use hs_hydrology::infiltration::InfiltrationState;
use hs_mesh::{Grid, Side};
use hs_model::hydrology::{Hyetograph, InfiltrationModel};
use hs_model::surface::{BoundaryCondition as Boundary, Equations, RatingCurve};
use rayon::prelude::*;

/// Aceleración de la gravedad (m/s²).
pub const G: f64 = 9.80665;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    First,
    Second,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub equations: Equations,
    /// Orden de las ecuaciones completas.
    pub order: Order,
    /// Número de Courant de las ecuaciones completas, hasta 0,5.
    pub courant: f64,
    /// Tirante bajo el cual el agua no se mueve (m). No se descarta.
    pub h_dry: f64,
    /// Paso máximo (s).
    pub dt_max: f64,
    /// Cada cuánto se aplican lluvia e infiltración (s).
    pub source_dt: f64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            equations: Equations::Full,
            order: Order::Second,
            courant: 0.45,
            h_dry: 1e-5,
            dt_max: 10.0,
            source_dt: 1.0,
        }
    }
}

/// Lo que el solver necesita de un material (Manning va en la malla).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceMaterial {
    pub infiltration: InfiltrationModel,
    /// Lámina retenida que no escurre (m).
    pub depression_m: f64,
}

/// Máximos por celda.
#[derive(Debug, Clone, PartialEq)]
pub struct Extremes {
    pub depth: Vec<f64>,
    pub speed: Vec<f64>,
    /// Tirante por velocidad (m²/s), simultáneos.
    pub depth_speed: Vec<f64>,
    /// Primer instante con al menos [`ARRIVAL_DEPTH`] de agua (s); NaN si nunca.
    pub arrival: Vec<f64>,
    /// Número de Froude con al menos [`FROUDE_DEPTH`] de agua.
    pub froude: Vec<f64>,
}

/// Tirante desde el que se registra el número de Froude (m): en láminas más
/// finas no dice nada del flujo principal.
pub const FROUDE_DEPTH: f64 = 0.01;

/// Tirante desde el que se considera que llegó el agua (m). Con lluvia, la
/// primera gota moja todo a la vez y no dice nada.
pub const ARRIVAL_DEPTH: f64 = 0.05;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Diagnostics {
    pub steps: u64,
    pub dt: f64,
    pub dt_min: f64,
    pub max_froude: f64,
    /// Veces que el limitador de vaciado redujo la salida de una celda.
    pub drained: u64,
    /// Volumen agregado al llevar a cero tirantes negativos (m³): redondeo.
    pub clipped_m3: f64,
    /// Cuánto pasó el agua el último nivel de una curva nivel–caudal (m).
    pub above_curve_m: f64,
}

/// Columnas de una fila, de `lo` a `hi` sin incluirla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub lo: usize,
    pub hi: usize,
}

impl Span {
    pub const EMPTY: Self = Self {
        lo: usize::MAX,
        hi: 0,
    };

    fn one(i: usize) -> Self {
        Self { lo: i, hi: i + 1 }
    }

    pub fn join(self, o: Self) -> Self {
        Self {
            lo: self.lo.min(o.lo),
            hi: self.hi.max(o.hi),
        }
    }

    fn wider(self, n: usize, nx: usize) -> Self {
        if self.lo >= self.hi {
            return self;
        }
        Self {
            lo: self.lo.saturating_sub(n),
            hi: (self.hi + n).min(nx),
        }
    }

    pub fn cells(self) -> std::ops::Range<usize> {
        self.lo.min(self.hi)..self.hi
    }

    /// Las caras de esas celdas a lo largo de la fila.
    pub fn faces(self) -> std::ops::Range<usize> {
        if self.lo >= self.hi {
            0..0
        } else {
            self.lo..self.hi + 1
        }
    }
}

/// Dónde puede haber movimiento en un paso. El agua avanza a lo sumo una celda
/// por etapa: con dos de margen alrededor de lo mojado alcanza, y el resto del
/// terreno no se toca.
#[derive(Debug, Default)]
pub(crate) struct Region {
    /// Lo mojado al empezar el paso, por fila (o bloque).
    pub wet: Vec<Span>,
    /// Con margen: celdas que se calculan.
    pub cells: Vec<Span>,
    /// También las del paso anterior, cuyos flujos hay que borrar.
    pub faces: Vec<Span>,
    /// El agua cambió en cualquier lado (lluvia, estado nuevo).
    pub everywhere: bool,
}

impl Region {
    fn new(ny: usize) -> Self {
        Self {
            wet: vec![Span::EMPTY; ny],
            cells: vec![Span::EMPTY; ny],
            faces: vec![Span::EMPTY; ny],
            everywhere: true,
        }
    }

    fn update(&mut self, nx: usize) {
        const MARGIN: usize = 2;
        let ny = self.wet.len();
        for j in 0..ny {
            let near = j.saturating_sub(MARGIN)..(j + MARGIN + 1).min(ny);
            let s = self.wet[near]
                .iter()
                .fold(Span::EMPTY, |a, b| a.join(*b))
                .wider(MARGIN, nx);
            self.faces[j] = s.join(self.cells[j]);
            self.cells[j] = s;
        }
        self.everywhere = false;
    }

    /// Caras entre la fila `j - 1` y la `j`.
    pub fn between(rows: &[Span], j: usize) -> Span {
        let above = if j > 0 { rows[j - 1] } else { Span::EMPTY };
        above.join(rows.get(j).copied().unwrap_or(Span::EMPTY))
    }
}

/// Pendientes ya aplicadas: valores de la celda en sus dos caras de un eje.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Faces {
    pub lo: State,
    pub hi: State,
}

/// Variables conservadas; `qy` positivo hacia el sur (filas crecientes).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Cell {
    pub h: f64,
    pub qx: f64,
    pub qy: f64,
}

pub(crate) struct EdgeFace {
    pub cell: usize,
    pub side: Side,
}

pub struct Solver {
    pub(crate) g: Grid,
    pub(crate) p: Params,
    pub(crate) boundaries: Vec<Boundary>,
    /// Caras de cada condición de borde.
    pub(crate) edges: Vec<Vec<EdgeFace>>,
    pub(crate) materials: Vec<SurfaceMaterial>,
    pub(crate) rain: Option<Hyetograph>,
    /// Cota de referencia: se resta para no perder dígitos.
    pub(crate) datum: f64,
    pub(crate) time: f64,
    pub(crate) source_time: f64,
    pub(crate) u: Vec<Cell>,
    old: Vec<Cell>,
    /// Lámina retenida en depresiones (m).
    pub(crate) retained: Vec<f64>,
    infiltration: Vec<InfiltrationState>,
    /// Agua que no entra en las unidades enteras de la placa de video (m³):
    /// redondeo de la carga.
    pub(crate) unresolved_m3: f64,
    /// Tirante, cota del agua y velocidades al empezar la etapa.
    pub(crate) level: Vec<Level>,
    pub(crate) rx: Vec<Faces>,
    pub(crate) ry: Vec<Faces>,
    pub(crate) fx: Vec<Flux>,
    pub(crate) fy: Vec<Flux>,
    /// Fracción de la salida que cada celda puede entregar.
    pub(crate) supply: Vec<f64>,
    pub(crate) ledger: MassLedger,
    /// Volumen entrante y saliente por condición de borde (m³).
    pub(crate) edge_volumes: Vec<[NeumaierSum; 2]>,
    pub(crate) extremes: Extremes,
    pub(crate) diag: Diagnostics,
    pub(crate) previous: inertial::Previous,
    pub(crate) region: Region,
    /// Vecindades de una malla con bloques; las de la uniforme se calculan.
    pub(crate) links: Option<Box<Links>>,
    /// Celdas por fila, o por bloque: la unidad de reparto entre núcleos.
    pub(crate) row: usize,
    pub(crate) accel: Option<Accelerated>,
}

fn bad<T>(m: impl Into<String>) -> HsResult<T> {
    Err(HsError::InvalidInput(m.into()))
}

/// Filas mínimas por tarea: con menos celdas, repartir cuesta más que calcular.
pub(crate) fn rows_per_task(nx: usize) -> usize {
    (4096 / nx).max(1)
}

/// Sin saltos: el signo cambia de celda a celda y la predicción fallaría.
fn minmod(a: f64, b: f64) -> f64 {
    let m = a.abs().min(b.abs()).copysign(a);
    if a * b > 0.0 { m } else { 0.0 }
}

impl Solver {
    pub fn new(
        grid: &Grid,
        params: Params,
        boundaries: Vec<Boundary>,
        materials: Vec<SurfaceMaterial>,
        rain: Option<Hyetograph>,
    ) -> HsResult<Self> {
        grid.validate()?;
        let p = params;
        if !(p.courant > 0.0 && p.courant <= 0.5) {
            return bad("el número de Courant debe estar entre 0 y 0,5");
        }
        if !(p.h_dry > 0.0 && p.h_dry <= 0.01) {
            return bad("el umbral seco debe estar entre 0 y 1 cm");
        }
        let positive = |v: f64| v.is_finite() && v > 0.0;
        if !positive(p.dt_max) || !positive(p.source_dt) {
            return bad("los pasos de tiempo deben ser positivos");
        }
        for b in &boundaries {
            b.validate()?;
        }
        for m in &materials {
            m.infiltration.validate()?;
            if !(m.depression_m.is_finite() && m.depression_m >= 0.0) {
                return bad("almacenamiento en depresiones inválido");
            }
        }
        if let Some(h) = &rain {
            h.validate()?;
        }
        let n = grid.len();
        let mut edges: Vec<Vec<EdgeFace>> = boundaries.iter().map(|_| Vec::new()).collect();
        for f in &grid.faces {
            let Some(e) = edges.get_mut(f.boundary as usize) else {
                return bad("una cara usa una condición de borde inexistente");
            };
            e.push(EdgeFace {
                cell: f.cell as usize,
                side: f.side,
            });
        }
        let mut infiltration = Vec::with_capacity(n);
        for c in 0..n {
            let Some(m) = materials.get(grid.material[c] as usize) else {
                return bad("una celda usa un material inexistente");
            };
            infiltration.push(InfiltrationState::new(&m.infiltration));
        }
        if boundaries.iter().zip(&edges).any(|(b, e)| {
            matches!(b, Boundary::NormalDepth { .. })
                && e.iter().any(|f| grid.manning[f.cell] <= 0.0)
        }) {
            return bad("la salida con tirante normal necesita Manning > 0");
        }
        let datum = (0..n)
            .filter(|c| grid.active[*c])
            .map(|c| grid.z[c])
            .fold(f64::INFINITY, f64::min);
        if grid.blocks.is_some() && p.equations == Equations::LocalInertial {
            return bad("la inercial local necesita todas las celdas del mismo tamaño");
        }
        let links = Links::new(grid).map(Box::new);
        let (faces_x, faces_y) = links
            .as_ref()
            .map_or(((grid.nx + 1) * grid.ny, grid.nx * (grid.ny + 1)), |l| {
                l.count()
            });
        let row = grid.row();
        let mut g = grid.clone();
        for (z, active) in g.z.iter_mut().zip(&g.active) {
            *z = if *active { *z - datum } else { 0.0 };
        }
        Ok(Self {
            edge_volumes: vec![Default::default(); boundaries.len()],
            fx: vec![Flux::default(); faces_x],
            fy: vec![Flux::default(); faces_y],
            level: vec![[0.0; 4]; n],
            rx: vec![Faces::default(); n],
            ry: vec![Faces::default(); n],
            u: vec![Cell::default(); n],
            old: vec![Cell::default(); n],
            retained: vec![0.0; n],
            supply: vec![1.0; n],
            extremes: Extremes {
                depth: vec![0.0; n],
                speed: vec![0.0; n],
                depth_speed: vec![0.0; n],
                arrival: vec![f64::NAN; n],
                froude: vec![0.0; n],
            },
            g,
            p,
            boundaries,
            edges,
            materials,
            rain,
            datum,
            time: 0.0,
            source_time: 0.0,
            infiltration,
            unresolved_m3: 0.0,
            previous: Default::default(),
            region: Region::new(n / row),
            links,
            row,
            accel: None,
            ledger: MassLedger::new(0.0),
            diag: Diagnostics {
                dt_min: f64::INFINITY,
                ..Default::default()
            },
        })
    }

    /// Estado inicial `[tirante, velocidad este, velocidad norte]` por celda.
    /// Reinicia el balance.
    pub fn set_state(&mut self, f: impl Fn(usize) -> [f64; 3]) {
        for c in 0..self.g.len() {
            if self.g.active[c] {
                let [h, u, v] = f(c);
                let h = h.max(0.0);
                self.u[c] = Cell {
                    h,
                    qx: h * u,
                    qy: -h * v,
                };
            }
        }
        self.unresolved_m3 = 0.0;
        self.ledger = MassLedger::new(self.storage());
        self.edge_volumes.fill(Default::default());
        self.region.everywhere = true;
        self.track();
        self.reload();
    }

    /// Libera lo que sólo usa la CPU: dos tercios de la memoria.
    pub(crate) fn drop_scratch(&mut self) {
        self.old = Vec::new();
        self.level = Vec::new();
        (self.rx, self.ry) = (Vec::new(), Vec::new());
        (self.fx, self.fy) = (Vec::new(), Vec::new());
        self.supply = Vec::new();
        self.infiltration = Vec::new();
    }

    pub fn time(&self) -> f64 {
        self.time
    }

    pub fn grid(&self) -> &Grid {
        &self.g
    }

    /// Tirante, incluida la lámina retenida en depresiones (m).
    pub fn depth(&self, c: usize) -> f64 {
        self.u[c].h + self.retained[c]
    }

    /// Velocidad `[este, norte]` (m/s).
    pub fn velocity(&self, c: usize) -> [f64; 2] {
        let (u, v) = self.uv(c);
        [u, -v]
    }

    pub fn speed(&self, c: usize) -> f64 {
        let (u, v) = self.uv(c);
        norm(u, v)
    }

    pub fn extremes(&self) -> &Extremes {
        &self.extremes
    }

    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diag
    }

    pub fn ledger(&self) -> &MassLedger {
        &self.ledger
    }

    /// Volumen `[entrante, saliente]` acumulado en una condición de borde (m³).
    pub fn boundary_volume(&self, boundary: usize) -> [f64; 2] {
        self.edge_volumes[boundary].map(|s| s.value())
    }

    /// Volumen de agua sobre el terreno (m³), a la última sincronización.
    pub fn storage(&self) -> f64 {
        let mut s = NeumaierSum::default();
        let rows = self.u.chunks(self.row).zip(self.retained.chunks(self.row));
        for (j, (us, rs)) in rows.enumerate() {
            let area = self.g.row_size(j).powi(2);
            for (u, r) in us.iter().zip(rs) {
                s.add(u.h * area);
                s.add(*r * area);
            }
        }
        s.value() * self.g.fine_area() + self.unresolved_m3
    }

    /// Tirante que puede moverse, sin la lámina retenida (m).
    pub fn free_depth(&self, c: usize) -> f64 {
        self.u[c].h
    }

    /// Cota del terreno en la celda (m).
    pub fn bed(&self, c: usize) -> f64 {
        self.datum + self.g.z[c]
    }

    /// Agrega (positivo) o quita (negativo) agua de una celda activa, m³.
    /// No quita más que lo que puede moverse. Devuelve lo aplicado.
    /// El agua que entra no trae cantidad de movimiento horizontal.
    pub fn exchange(&mut self, c: usize, volume_m3: f64) -> f64 {
        assert!(self.g.active[c] && volume_m3.is_finite());
        let area = self.g.area(c);
        self.refresh(c);
        let u = &mut self.u[c];
        let old = u.h;
        u.h = (old + volume_m3 / area).max(0.0);
        if let Some(a) = &mut self.accel {
            u.h = a.set_depth(c, u.h);
        }
        if u.h < self.p.h_dry {
            u.qx = 0.0;
            u.qy = 0.0;
        } else if u.h < old {
            let r = u.h / old;
            u.qx *= r;
            u.qy *= r;
        }
        let applied = (u.h - old) * area;
        let (i, j) = (c % self.row, c / self.row);
        self.region.cells[j] = self.region.cells[j].join(Span::one(i));
        let term = if applied >= 0.0 {
            MassTerm::NetworkInflow
        } else {
            MassTerm::NetworkOutflow
        };
        self.ledger.record(term, applied.abs());
        applied
    }

    fn uv(&self, c: usize) -> (f64, f64) {
        velocity(&self.u[c], self.p.h_dry)
    }

    /// Avanza hasta `t` exactamente y sincroniza. `tick` se llama cada uno o
    /// varios pasos; para leer algo más que el tiempo tiene que sincronizar.
    pub fn advance_to(&mut self, t: f64, mut tick: impl FnMut(&mut Self)) -> HsResult<()> {
        while self.time < t {
            if self.accel.is_some() {
                self.accelerated(t - self.time, false);
                self.health()?;
            } else {
                self.step(t - self.time);
            }
            tick(self);
        }
        self.apply_sources();
        self.sync();
        self.health()
    }

    /// Avanza hasta `t` exactamente y sincroniza.
    ///
    /// # Panics
    /// Si falla la placa de video; en la CPU, nunca.
    pub fn run_until(&mut self, t: f64) {
        if let Err(e) = self.advance_to(t, |_| ()) {
            panic!("{e}");
        }
    }

    /// Un paso de a lo sumo `limit` segundos. Devuelve el paso usado. Con placa
    /// de video hay que mirar [`Solver::health`] después.
    pub fn step(&mut self, limit: f64) -> f64 {
        if self.accel.is_some() {
            return self.accelerated(limit, true);
        }
        let mut dt = self.stable_dt();
        // Sin dejar un resto ínfimo para el paso siguiente.
        if dt >= limit {
            dt = limit;
        } else if dt > 0.5 * limit {
            dt = 0.5 * limit;
        }
        self.advance(dt);
        self.time = if dt == limit {
            self.time + limit
        } else {
            self.time + dt
        };
        self.apply_due_sources();
        self.track();
        dt
    }

    pub(crate) fn apply_due_sources(&mut self) {
        if self.time - self.source_time >= self.p.source_dt * (1.0 - 1e-9) {
            self.apply_sources();
        }
    }

    fn stable_dt(&mut self) -> f64 {
        let h_dry = self.p.h_dry;
        let nx = self.row;
        let rows = rows_per_task(nx);
        let g = &self.g;
        // En la inercial local la velocidad del agua no limita el paso.
        let (advection, courant) = match self.p.equations {
            Equations::Full => (1.0, self.p.courant),
            Equations::LocalInertial => (0.0, inertial::COURANT),
        };
        let Region {
            wet,
            cells,
            everywhere,
            ..
        } = &mut self.region;
        let (cells, everywhere) = (&*cells, *everywhere);
        let (mut s, froude) = self
            .u
            .par_chunks(nx)
            .zip(wet.par_iter_mut())
            .enumerate()
            .with_min_len(rows)
            .map(|(j, (row, wet))| {
                let mut best = (0.0f64, 0.0f64);
                *wet = Span::EMPTY;
                let range = if everywhere { 0..nx } else { cells[j].cells() };
                for i in range {
                    let u = &row[i];
                    if u.h < h_dry {
                        continue;
                    }
                    *wet = wet.join(Span::one(i));
                    let (a, b) = velocity(u, h_dry);
                    let c = (G * u.h).sqrt();
                    let s = advection * a.abs().max(b.abs()) + c;
                    best.0 = best.0.max(s);
                    best.1 = best.1.max(norm(a, b) / c);
                }
                // Una celda más grande tarda más en cruzarse.
                best.0 /= g.row_size(j);
                best
            })
            .reduce(|| (0.0, 0.0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
        self.diag.max_froude = self.diag.max_froude.max(froude);
        for (b, e) in self.boundaries.iter().zip(&self.edges) {
            if matches!(b, Boundary::Discharge(_) | Boundary::Stage(_)) {
                for f in e {
                    let w = &mut self.region.wet[f.cell / nx];
                    *w = w.join(Span::one(f.cell % nx));
                }
            }
        }
        match &self.links {
            None => self.region.update(nx),
            Some(l) => self.region.update_blocks(l),
        }
        // Lo que está por entrar por los bordes también limita el paso.
        for (b, e) in self.boundaries.iter().zip(&self.edges) {
            match b {
                Boundary::Discharge(q) if !e.is_empty() => {
                    let q = q.max_between(self.time, self.time + self.p.dt_max);
                    let level = self.critical_level(e, q);
                    for f in e {
                        s = s.max(
                            (1.0 + advection) * (G * (level - self.g.z[f.cell]).max(0.0)).sqrt(),
                        );
                    }
                }
                Boundary::Stage(h) => {
                    let level = h.max_between(self.time, self.time + self.p.dt_max) - self.datum;
                    for f in e {
                        s = s.max(
                            (1.0 + advection) * (G * (level - self.g.z[f.cell]).max(0.0)).sqrt(),
                        );
                    }
                }
                _ => {}
            }
        }
        if s > 0.0 {
            (courant * self.g.dx / s).min(self.p.dt_max)
        } else {
            self.p.dt_max.min(self.p.source_dt)
        }
    }

    /// Nivel con el que `q` entra en régimen crítico repartido por el borde:
    /// las celdas más bajas reciben más y las que quedan por encima, nada.
    pub(crate) fn critical_level(&self, e: &[EdgeFace], q: f64) -> f64 {
        let lo = e
            .iter()
            .map(|f| self.g.z[f.cell])
            .fold(f64::INFINITY, f64::min);
        if q <= 0.0 {
            return lo;
        }
        let (mut a, mut b) = (
            lo,
            lo + (q / self.g.dx).powi(2).cbrt() / G.cbrt() * 1.000001,
        );
        for _ in 0..60 {
            let m = 0.5 * (a + b);
            let t: f64 = e.iter().map(|f| critical_q(m - self.g.z[f.cell])).sum();
            if t * self.g.dx < q { a = m } else { b = m }
        }
        b
    }

    fn advance(&mut self, dt: f64) {
        let t = self.time + 0.5 * dt;
        if self.p.equations == Equations::LocalInertial {
            self.advance_inertial(dt, t);
        } else if self.p.order == Order::First {
            self.stage(dt, t, 1.0);
        } else {
            // Heun: media entre el estado inicial y dos pasos de Euler.
            let nx = self.row;
            let rows = rows_per_task(nx);
            self.old
                .par_chunks_mut(nx)
                .zip(self.u.par_chunks(nx))
                .zip(&self.region.cells)
                .with_min_len(rows)
                .for_each(|((o, u), s)| o[s.cells()].copy_from_slice(&u[s.cells()]));
            self.stage(dt, t, 0.5);
            self.stage(dt, t, 0.5);
            let h_dry = self.p.h_dry;
            self.u
                .par_chunks_mut(nx)
                .zip(self.old.par_chunks(nx))
                .zip(&self.region.cells)
                .with_min_len(rows)
                .for_each(|((u, o), s)| {
                    for (u, o) in u[s.cells()].iter_mut().zip(&o[s.cells()]) {
                        u.h = 0.5 * (u.h + o.h);
                        u.qx = 0.5 * (u.qx + o.qx);
                        u.qy = 0.5 * (u.qy + o.qy);
                        if u.h < h_dry {
                            u.qx = 0.0;
                            u.qy = 0.0;
                        }
                    }
                });
        }
        self.diag.steps += 1;
        self.diag.dt = dt;
        self.diag.dt_min = self.diag.dt_min.min(dt);
    }

    /// Etapa de Euler. `weight` es el peso de sus flujos en el balance.
    fn stage(&mut self, dt: f64, t: f64, weight: f64) {
        self.levels();
        if let Some(l) = self.links.take() {
            self.reconstruct_blocks(&l);
            self.fluxes_blocks(&l);
            self.links = Some(l);
        } else {
            self.reconstruct();
            self.fluxes();
        }
        self.edge_fluxes(t);
        if let Some(l) = self.links.take() {
            self.limit_outflow_blocks(&l, dt);
            self.links = Some(l);
        } else {
            self.limit_outflow(dt);
        }
        self.record_edges(dt * weight);
        if let Some(l) = self.links.take() {
            self.update_blocks(&l, dt, weight);
            self.links = Some(l);
        } else {
            self.update(dt, weight);
        }
    }

    fn levels(&mut self) {
        let h_dry = self.p.h_dry;
        let nx = self.row;
        let rows = rows_per_task(nx);
        let spans = &self.region.cells;
        self.level
            .par_chunks_mut(nx)
            .zip(self.u.par_chunks(nx))
            .zip(self.g.z.par_chunks(nx))
            .zip(spans)
            .with_min_len(rows)
            .for_each(|(((level, u), z), s)| {
                for i in s.cells() {
                    let (a, b) = velocity(&u[i], h_dry);
                    level[i] = [u[i].h, z[i] + u[i].h, a, b];
                }
            });
    }

    pub(crate) fn second_order(&self) -> bool {
        self.p.order == Order::Second
    }

    fn reconstruct(&mut self) {
        let h_dry = self.p.h_dry;
        let nx = self.g.nx;
        let rows = rows_per_task(nx);
        let spans = &self.region.cells;
        let (g, level) = (&self.g, &self.level);
        let second = self.second_order();
        self.rx
            .par_chunks_mut(nx)
            .zip(self.ry.par_chunks_mut(nx))
            .zip(spans)
            .enumerate()
            .with_min_len(rows)
            .for_each(|(j, ((rx, ry), s))| {
                // La segunda velocidad es la tangencial a la cara.
                let turned = |c: usize| {
                    let [h, w, a, b] = level[c];
                    [h, w, b, a]
                };
                for i in s.cells() {
                    let c = j * nx + i;
                    if !g.active[c] {
                        continue;
                    }
                    let (sx, sy) = (level[c], turned(c));
                    rx[i] = Faces::flat(&sx, g.z[c]);
                    ry[i] = Faces::flat(&sy, g.z[c]);
                    if !second || sx[0] < h_dry {
                        continue;
                    }
                    let west = (i > 0 && g.active[c - 1]).then(|| level[c - 1]);
                    let east = (i + 1 < nx && g.active[c + 1]).then(|| level[c + 1]);
                    rx[i] = muscl(&sx, west, east, h_dry);
                    let north = (j > 0 && g.active[c - nx]).then(|| turned(c - nx));
                    let south = (j + 1 < g.ny && g.active[c + nx]).then(|| turned(c + nx));
                    ry[i] = muscl(&sy, north, south, h_dry);
                }
            });
    }

    /// Nivel de entrada en régimen crítico y factor que hace que la suma de los
    /// caudales de las caras sea exactamente `q`.
    pub(crate) fn inflow_share(&self, e: &[EdgeFace], q: f64) -> (f64, f64) {
        let level = self.critical_level(e, q);
        let sum: f64 = e.iter().map(|f| critical_q(level - self.g.z[f.cell])).sum();
        let share = if sum > 0.0 {
            q / (sum * self.g.dx)
        } else {
            0.0
        };
        (level, share)
    }

    /// Capacidad de conducción de una celda por unidad de ancho (Manning).
    pub(crate) fn conveyance(&self, c: usize) -> f64 {
        let h = self.u[c].h;
        if h < self.p.h_dry {
            0.0
        } else {
            h * h.powf(2.0 / 3.0) / self.g.manning[c].max(1e-3)
        }
    }

    /// Caudal específico por unidad de conducción para que por el borde salga
    /// lo que indica la curva, y cuánto la supera el nivel. El nivel es el medio
    /// de las celdas del borde, pesado por su conducción.
    pub(crate) fn rating_share(&self, e: &[EdgeFace], curve: &RatingCurve) -> (f64, f64) {
        let (mut sum, mut level) = (0.0, 0.0);
        for f in e {
            let k = self.conveyance(f.cell);
            sum += k;
            level += k * (self.g.z[f.cell] + self.u[f.cell].h);
        }
        if sum <= 0.0 {
            return (0.0, 0.0);
        }
        let level = self.datum + level / sum;
        (
            curve.at(level) / (sum * self.g.dx),
            (level - curve.top()).max(0.0),
        )
    }

    fn fluxes(&mut self) {
        let (g, u) = (&self.g, &self.u);
        let (nx, ny, h_dry) = (g.nx, g.ny, self.p.h_dry);
        let rows = rows_per_task(nx);
        let (rx, ry) = (&self.rx, &self.ry);
        let spans = &self.region.faces;
        self.fx
            .par_chunks_mut(nx + 1)
            .enumerate()
            .with_min_len(rows)
            .for_each(|(j, row)| {
                for i in spans[j].faces() {
                    let f = &mut row[i];
                    let l = (i > 0 && g.active[j * nx + i - 1]).then(|| j * nx + i - 1);
                    let r = (i < nx && g.active[j * nx + i]).then(|| j * nx + i);
                    *f = match (l, r) {
                        (Some(a), Some(b)) => between(u, h_dry, a, b, rx[a].hi, rx[b].lo),
                        (Some(a), None) => flux::wall_after(rx[a].hi),
                        (None, Some(b)) => flux::wall_before(rx[b].lo),
                        (None, None) => Flux::default(),
                    };
                }
            });
        self.fy
            .par_chunks_mut(nx)
            .enumerate()
            .with_min_len(rows)
            .for_each(|(j, row)| {
                for i in Region::between(spans, j).cells() {
                    let f = &mut row[i];
                    let l = (j > 0 && g.active[(j - 1) * nx + i]).then(|| (j - 1) * nx + i);
                    let r = (j < ny && g.active[j * nx + i]).then(|| j * nx + i);
                    *f = match (l, r) {
                        (Some(a), Some(b)) => between(u, h_dry, a, b, ry[a].hi, ry[b].lo),
                        (Some(a), None) => flux::wall_after(ry[a].hi),
                        (None, Some(b)) => flux::wall_before(ry[b].lo),
                        (None, None) => Flux::default(),
                    };
                }
            });
    }

    /// Índice de la cara en `fx` o `fy`, si es del eje x y signo de la normal
    /// saliente respecto del eje.
    pub(crate) fn locate(&self, f: &EdgeFace) -> (usize, bool, f64) {
        let (nx, c) = (self.g.nx, f.cell);
        if let Some(l) = &self.links {
            let x_axis = matches!(f.side, Side::West | Side::East);
            let ahead = matches!(f.side, Side::East | Side::South);
            return (l.edge(c, f.side), x_axis, if ahead { 1.0 } else { -1.0 });
        }
        let (i, j) = (c % nx, c / nx);
        match f.side {
            Side::West => (j * (nx + 1) + i, true, -1.0),
            Side::East => (j * (nx + 1) + i + 1, true, 1.0),
            Side::North => (c, false, -1.0),
            Side::South => (c + nx, false, 1.0),
        }
    }

    fn edge_fluxes(&mut self, t: f64) {
        for (k, b) in self.boundaries.iter().enumerate() {
            let e = &self.edges[k];
            if e.is_empty() {
                continue;
            }
            let (level, share) = match b {
                Boundary::Discharge(q) => self.inflow_share(e, q.at(t)),
                Boundary::Stage(h) => (h.at(t) - self.datum, 0.0),
                Boundary::Rating(c) => {
                    let (share, above) = self.rating_share(e, c);
                    self.diag.above_curve_m = self.diag.above_curve_m.max(above);
                    (0.0, share)
                }
                _ => (0.0, 0.0),
            };
            for f in e {
                let (at, x_axis, sign) = self.locate(f);
                let r = if x_axis {
                    &self.rx[f.cell]
                } else {
                    &self.ry[f.cell]
                };
                let mut s = if sign > 0.0 { r.hi } else { r.lo };
                s.u *= sign;
                let dry = self.u[f.cell].h < self.p.h_dry;
                let (m, p, tan) = match b {
                    Boundary::FreeFall if !dry => flux::free_fall(s),
                    Boundary::NormalDepth { slope } if !dry => {
                        flux::normal_depth(s, *slope, self.g.manning[f.cell])
                    }
                    Boundary::Rating(_) if !dry => {
                        flux::outflow(s, share * self.conveyance(f.cell))
                    }
                    Boundary::Discharge(_) => {
                        flux::inflow(s, critical_q(level - self.g.z[f.cell]) * share)
                    }
                    Boundary::Stage(_) => {
                        let (m, p, tan) = flux::stage(s, level);
                        if dry && m > 0.0 {
                            (0.0, p, 0.0)
                        } else {
                            (m, p, tan)
                        }
                    }
                    _ => flux::wall(s),
                };
                let out = Flux {
                    mass: sign * m,
                    normal_left: p,
                    normal_right: p,
                    tangential: sign * tan,
                };
                if x_axis {
                    self.fx[at] = out;
                } else {
                    self.fy[at] = out;
                }
            }
        }
    }

    /// Reduce la salida de las celdas que entregarían más agua de la que
    /// tienen. Conserva el volumen: cada cara se escala una sola vez.
    pub(crate) fn limit_outflow(&mut self, dt: f64) {
        let nx = self.g.nx;
        let rows = rows_per_task(nx);
        let k = dt / self.g.dx;
        let (fx, fy, u, active) = (&self.fx, &self.fy, &self.u, &self.g.active);
        let spans = &self.region.cells;
        let drained: u64 = self
            .supply
            .par_chunks_mut(nx)
            .enumerate()
            .with_min_len(rows)
            .map(|(j, row)| {
                let mut n = 0;
                for i in spans[j].cells() {
                    let s = &mut row[i];
                    let c = j * nx + i;
                    // Lo que "sale" de una celda fuera del dominio es agua que
                    // entra por el borde: no se limita.
                    if !active[c] {
                        *s = 1.0;
                        continue;
                    }
                    let x = j * (nx + 1) + i;
                    let out = k
                        * (fx[x + 1].mass.max(0.0) - fx[x].mass.min(0.0)
                            + fy[c + nx].mass.max(0.0)
                            - fy[c].mass.min(0.0));
                    *s = if out > u[c].h {
                        n += 1;
                        u[c].h / out
                    } else {
                        1.0
                    };
                }
                n
            })
            .sum();
        if drained == 0 {
            return;
        }
        self.diag.drained += drained;
        let supply = &self.supply;
        let scale = |f: &mut Flux, a: Option<usize>, b: Option<usize>| {
            let donor = if f.mass > 0.0 { a } else { b };
            // Sin donante es una entrada por el borde de la malla.
            let s = donor.map_or(1.0, |c| supply[c]);
            f.mass *= s;
            f.tangential *= s;
        };
        self.fx
            .par_chunks_mut(nx + 1)
            .enumerate()
            .with_min_len(rows)
            .for_each(|(j, row)| {
                for i in spans[j].faces() {
                    scale(
                        &mut row[i],
                        (i > 0).then(|| j * nx + i - 1),
                        (i < nx).then(|| j * nx + i),
                    );
                }
            });
        let ny = self.g.ny;
        self.fy
            .par_chunks_mut(nx)
            .enumerate()
            .with_min_len(rows)
            .for_each(|(j, row)| {
                for i in Region::between(spans, j).cells() {
                    scale(
                        &mut row[i],
                        (j > 0).then(|| (j - 1) * nx + i),
                        (j < ny).then(|| j * nx + i),
                    );
                }
            });
    }

    pub(crate) fn record_edges(&mut self, dt: f64) {
        for b in 0..self.edges.len() {
            let mut sums = [NeumaierSum::default(); 2];
            for f in &self.edges[b] {
                let (at, x_axis, sign) = self.locate(f);
                let m = sign * if x_axis { self.fx[at] } else { self.fy[at] }.mass;
                sums[usize::from(m > 0.0)].add(m.abs());
            }
            let terms = [MassTerm::BoundaryInflow, MassTerm::BoundaryOutflow];
            for (k, term) in terms.into_iter().enumerate() {
                let v = sums[k].value() * dt * self.g.dx;
                self.edge_volumes[b][k].add(v);
                self.ledger.record(term, v);
            }
        }
    }

    fn update(&mut self, dt: f64, weight: f64) {
        let g = &self.g;
        let nx = g.nx;
        let rows = rows_per_task(nx);
        let k = dt / g.dx;
        let (fx, fy, rx, ry) = (&self.fx, &self.fy, &self.rx, &self.ry);
        let h_dry = self.p.h_dry;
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
                    let lost;
                    (*u, lost) = advance_cell(
                        u,
                        [w, e, n, s],
                        (&rx[c], &ry[c]),
                        (k, dt, h_dry, g.manning[c]),
                    );
                    clipped += lost;
                }
                clipped
            })
            .collect();
        self.diag.clipped_m3 += clipped.iter().sum::<f64>() * g.fine_area() * weight;
    }

    /// Algún material retiene o infiltra agua.
    pub(crate) fn soaks(&self) -> bool {
        self.materials
            .iter()
            .any(|m| m.infiltration != InfiltrationModel::Impervious || m.depression_m > 0.0)
    }

    /// Lluvia e infiltración acumuladas desde la última aplicación.
    fn apply_sources(&mut self) {
        let dt = self.time - self.source_time;
        if dt <= 0.0 {
            return;
        }
        let rain = self
            .rain
            .as_ref()
            .map_or(0.0, |h| h.depth_between(self.source_time, self.time));
        self.source_time = self.time;
        if rain == 0.0 && !self.soaks() {
            return;
        }
        if self.accel.is_some() {
            return self.accelerated_sources(dt, rain);
        }
        self.region.everywhere = true;
        let (g, materials) = (&self.g, &self.materials);
        let nx = self.row;
        let rows = rows_per_task(nx);
        let sums: Vec<(f64, f64)> = self
            .u
            .par_chunks_mut(nx)
            .zip(self.retained.par_chunks_mut(nx))
            .zip(self.infiltration.par_chunks_mut(nx))
            .enumerate()
            .with_min_len(rows)
            .map(|(j, ((us, rs), states))| {
                let (mut fell, mut lost) = (NeumaierSum::default(), NeumaierSum::default());
                let area = g.row_size(j).powi(2);
                for (i, u) in us.iter_mut().enumerate() {
                    let c = j * nx + i;
                    if !g.active[c] {
                        continue;
                    }
                    let m = &materials[g.material[c] as usize];
                    let p = rain * g.rain_factor[c];
                    fell.add(p * area);
                    let before = u.h + rs[i];
                    let inf =
                        (states[i].step(&m.infiltration, dt, p / dt, before) * dt).min(before + p);
                    lost.add(inf * area);
                    // Primero se llena la depresión; el resto escurre.
                    let total = (before + p - inf).max(0.0);
                    let retained = total.min(m.depression_m);
                    let h = total - retained;
                    // El agua que se va se lleva su cantidad de movimiento.
                    if h < u.h {
                        let r = h / u.h;
                        u.qx *= r;
                        u.qy *= r;
                    }
                    u.h = h;
                    rs[i] = retained;
                }
                (fell.value(), lost.value())
            })
            .collect();
        let (mut fell, mut lost) = (NeumaierSum::default(), NeumaierSum::default());
        for (a, b) in sums {
            fell.add(a);
            lost.add(b);
        }
        let area = g.fine_area();
        self.ledger
            .record(MassTerm::Precipitation, fell.value() * area);
        self.ledger
            .record(MassTerm::Infiltration, lost.value() * area);
    }

    fn track(&mut self) {
        let nx = self.row;
        let rows = rows_per_task(nx);
        let (u, retained, h_dry, t) = (&self.u, &self.retained, self.p.h_dry, self.time);
        let (spans, everywhere) = (&self.region.cells, self.region.everywhere);
        let e = &mut self.extremes;
        e.depth
            .par_chunks_mut(nx)
            .zip(e.speed.par_chunks_mut(nx))
            .zip(e.depth_speed.par_chunks_mut(nx))
            .zip(e.arrival.par_chunks_mut(nx))
            .zip(e.froude.par_chunks_mut(nx))
            .enumerate()
            .with_min_len(rows)
            .for_each(|(j, ((((d, s), ds), a), fr))| {
                let range = if everywhere { 0..nx } else { spans[j].cells() };
                for i in range {
                    let c = j * nx + i;
                    let q = &u[c];
                    let depth = q.h + retained[c];
                    d[i] = d[i].max(depth);
                    if depth >= ARRIVAL_DEPTH && a[i].is_nan() {
                        a[i] = t;
                    }
                    if q.h >= h_dry {
                        let (x, y) = velocity(q, h_dry);
                        let v = norm(x, y);
                        s[i] = s[i].max(v);
                        ds[i] = ds[i].max(q.h * v);
                        if q.h >= FROUDE_DEPTH {
                            fr[i] = fr[i].max(v / (G * q.h).sqrt());
                        }
                    }
                }
            });
    }
}

/// Flujo entre las celdas `a` y `b`, con sus estados en la cara.
#[inline]
pub(crate) fn between(u: &[Cell], h_dry: f64, a: usize, b: usize, l: State, r: State) -> Flux {
    if u[a].h < h_dry && u[b].h < h_dry {
        return Flux::default();
    }
    let mut f = flux::interior(l, r);
    // El agua por debajo del umbral seco no se mueve.
    if u[if f.mass > 0.0 { a } else { b }].h < h_dry {
        f.mass = 0.0;
        f.tangential = 0.0;
    }
    f
}

/// Estado de una celda después de una etapa, y la lámina agregada al llevar a
/// cero un tirante negativo. `faces` son los flujos al oeste, este, norte y sur;
/// `values`, los de la celda en sus caras por eje; al final, paso sobre tamaño
/// de celda, paso, umbral seco y Manning.
#[inline]
pub(crate) fn advance_cell(
    u: &Cell,
    [w, e, n, s]: [&Flux; 4],
    (a, b): (&Faces, &Faces),
    (k, dt, h_dry, manning): (f64, f64, f64, f64),
) -> (Cell, f64) {
    let mut h = u.h - k * ((e.mass - w.mass) + (s.mass - n.mass));
    let mut clipped = 0.0;
    if h < 0.0 {
        clipped = -h;
        h = 0.0;
    }
    if h < h_dry {
        let still = Cell {
            h,
            ..Default::default()
        };
        return (still, clipped);
    }
    // Pendiente de fondo dentro de la celda.
    let sx = 0.5 * G * (a.lo.h + a.hi.h) * (a.hi.z - a.lo.z);
    let sy = 0.5 * G * (b.lo.h + b.hi.h) * (b.hi.z - b.lo.z);
    let qx = u.qx - k * ((e.normal_left - w.normal_right + sx) + (s.tangential - n.tangential));
    let qy = u.qy - k * ((s.normal_left - n.normal_right + sy) + (e.tangential - w.tangential));
    let r = friction(h, norm(qx, qy), manning, dt);
    let moved = Cell {
        h,
        qx: qx * r,
        qy: qy * r,
    };
    (moved, clipped)
}

fn velocity(u: &Cell, h_dry: f64) -> (f64, f64) {
    if u.h < h_dry {
        (0.0, 0.0)
    } else {
        (u.qx / u.h, u.qy / u.h)
    }
}

/// Módulo; `hypot` cuida desbordes que acá no pueden darse y cuesta el triple.
pub(crate) fn norm(a: f64, b: f64) -> f64 {
    (a * a + b * b).sqrt()
}

pub(crate) fn critical_q(h: f64) -> f64 {
    if h > 0.0 { h * (G * h).sqrt() } else { 0.0 }
}

/// Factor por el que la fricción reduce el caudal: Euler implícito exacto de
/// `dq/dt = −g n² |q| q / h^(7/3)`.
fn friction(h: f64, q: f64, manning: f64, dt: f64) -> f64 {
    if manning <= 0.0 || q == 0.0 {
        return 1.0;
    }
    let k = dt * G * manning * manning / (h * h * h.cbrt());
    2.0 / (1.0 + (1.0 + 4.0 * k * q).sqrt())
}

/// Tirante, cota del agua, velocidad normal y tangencial de una celda.
pub(crate) type Level = [f64; 4];

impl Faces {
    /// Sin pendientes.
    pub fn flat(s: &Level, z: f64) -> Self {
        let s = State {
            h: s[0],
            z,
            u: s[2],
            v: s[3],
        };
        Self { lo: s, hi: s }
    }
}

/// Cuánto vale la celda `n` para extender la superficie del agua de `s`, de 0 a
/// 1: si es terreno seco o una película, su cota no es la de esa superficie.
/// Continuo, para que cruzar el umbral seco no cambie el flujo de golpe.
#[inline]
pub(crate) fn wetness(n: &Level, s: &Level, h_dry: f64) -> f64 {
    ((n[0] - h_dry) / (0.5 * s[0])).clamp(0.0, 1.0)
}

/// Reconstrucción lineal limitada en un eje. En un borde se usa la única
/// diferencia disponible: sin ella la primera celda de una entrada queda de
/// primer orden y el error de tirante crece al refinar (MacDonald).
pub(crate) fn muscl(s: &Level, lo: Option<Level>, hi: Option<Level>, h_dry: f64) -> Faces {
    // Con un solo vecino nada limita la pendiente.
    let weight = |n: &Level| wetness(n, s, h_dry);
    let mut d = [0.0; 4];
    match (&lo, &hi) {
        (Some(a), Some(b)) => {
            for k in 0..4 {
                d[k] = minmod(s[k] - a[k], b[k] - s[k]);
            }
        }
        (Some(a), None) => {
            for k in 0..4 {
                d[k] = weight(a) * (s[k] - a[k]);
            }
        }
        (None, Some(b)) => {
            for k in 0..4 {
                d[k] = weight(b) * (b[k] - s[k]);
            }
        }
        (None, None) => {}
    }
    let [h, w, u, v] = *s;
    // El tirante en las caras no puede ser negativo.
    let half_h = (0.5 * d[0]).clamp(-0.5 * h, 0.5 * h);
    let half_w = 0.5 * d[1];
    let (h_lo, h_hi) = (h - half_h, h + half_h);
    let (du, dv) = (0.5 * d[2], 0.5 * d[3]);
    // Pesos que conservan la cantidad de movimiento media de la celda.
    let (k_lo, k_hi) = (h_hi / h, h_lo / h);
    // El fondo en la cara queda entre los de las dos celdas. Sin esto, donde el
    // agua se acelera sobre un cordón la pendiente de la superficie lo levanta.
    let own = w - h;
    let bed = |z: f64, n: &Option<Level>| match n {
        Some(n) => {
            let other = n[1] - n[0];
            z.clamp(own.min(other), own.max(other))
        }
        None => z,
    };
    Faces {
        lo: State {
            h: h_lo,
            z: bed(w - half_w - h_lo, &lo),
            u: u - k_lo * du,
            v: v - k_lo * dv,
        },
        hi: State {
            h: h_hi,
            z: bed(w + half_w - h_hi, &hi),
            u: u + k_hi * du,
            v: v + k_hi * dv,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Una película de agua cuesta arriba de una celda de borde no es la
    /// superficie de ese charco: que esté apenas por encima o por debajo del
    /// umbral seco no puede cambiar el flujo.
    #[test]
    fn a_film_next_to_an_edge_cell_changes_nothing() {
        let h_dry = 1e-5;
        let pool = [0.05, 0.14, -0.2, 0.0];
        let film = |h| [h, 0.23 + h, 0.0, 0.0];
        let lo = |h| muscl(&pool, None, Some(film(h)), h_dry).lo;
        let (below, above) = (lo(0.99 * h_dry), lo(1.01 * h_dry));
        assert!((below.z + below.h - 0.14).abs() < 1e-12, "{below:?}");
        assert!((below.h - above.h).abs() < 1e-5, "{below:?} {above:?}");
        assert!((below.z - above.z).abs() < 1e-5, "{below:?} {above:?}");
    }
}
