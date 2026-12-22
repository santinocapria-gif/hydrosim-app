//! Avance conjunto de la superficie y la red.
//!
//! La red avanza en pasos fijos (ventanas). Dentro de cada ventana la
//! superficie usa sus propios pasos y en cada uno se calcula el intercambio de
//! cada boca; la suma se entrega a la red como caudal lateral constante en la
//! ventana siguiente.
//!
//! Nada se crea ni se pierde en las bocas: el volumen que cambia en la celda
//! es el que se anota para la red. El caudal se limita a:
//! - el agua que hay en la celda;
//! - lo que iguala los dos niveles, contando lo ya entregado a la red en esta
//!   ventana. Sin este límite el retraso de un paso produce oscilaciones.
//!
//! SWMM integra el caudal lateral con la regla del trapecio: la mitad del
//! volumen de una ventana entra en ese paso y la otra mitad en el siguiente.
//! Lo que falta entrar figura como agua en tránsito.

use crate::{Connection, Layout, SurfaceOutfall};
use hs_core::{HsError, HsResult, MassTerm, NeumaierSum};
use hs_model::network::*;
use hs_network::inp::{InpOptions, segment_name, segments, write};
use hs_network::{ObjectKind, SwmmEngine, SwmmMassBalance};
use hs_surface::{G, Solver};
use std::path::Path;

/// SWMM descarta caudales laterales menores que 1e-5 pie³/s: por debajo de
/// esto el volumen se acumula para la ventana siguiente (m³/s).
const MIN_FLOW: f64 = 1e-6;
/// Largo máximo de los tramos en que se dividen los conductos (m). El volumen
/// que SWMM pierde al llenar un conducto seco es proporcional a este largo.
pub const MAX_SEGMENT: f64 = 10.0;
/// Tirante desde el que una celda impone su nivel a una descarga (m).
const WET: f64 = 1e-3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub duration_s: f64,
    /// Paso de la red (s).
    pub step_s: f64,
    /// Intervalo del informe y del binario de SWMM (s).
    pub report_s: f64,
}

/// Fracción del paso límite. Con 0,5 el cálculo es estable, pero al entrar en
/// carga de golpe SWMM crea volumen: 2,7 % con 0,5, 0,8 % con 0,2 y 0,05 % con
/// 0,1 (`communicating_basins_reach_the_same_level`).
const STEP_FACTOR: f64 = 0.2;

/// Paso de red recomendado (s): una fracción del que limita la onda en los
/// conductos y del que limita la oscilación entre cámara y conducto.
pub fn stable_step(n: &Network) -> f64 {
    let mut dt = 2.0f64;
    for l in &n.links {
        let LinkKind::Conduit(c) = &l.kind else {
            continue;
        };
        let (h, a) = (c.section.height(), c.section.area());
        let slope = n.slope(l).unwrap_or(0.0).abs();
        // Radio hidráulico a sección llena: D/4 en un círculo.
        let v = (h / 4.0).powf(2.0 / 3.0) * slope.sqrt() / c.manning;
        let length = c.length / segments(c, Some(MAX_SEGMENT)) as f64;
        dt = dt.min(length / ((G * h).sqrt() + v));
        for id in [l.from, l.to] {
            if let Some(k) = n.node(id).filter(|k| !k.is_outfall()) {
                let s = k.area_at(0.0);
                dt = dt.min((s * length / (G * a * c.barrels as f64)).sqrt());
            }
        }
    }
    (STEP_FACTOR * dt).max(0.01)
}

struct Node1d {
    swmm: usize,
    model: Node,
    head: f64,
    /// Volumen que ganó por los conductos y caudales externos, por segundo.
    trend: f64,
    /// Volumen intercambiado en la ventana, todavía no entregado (m³).
    window: f64,
    /// Caudal impuesto a la red en el último paso y en el anterior (m³/s).
    sent: f64,
    before: f64,
    volume: f64,
    external: f64,
    overflow: f64,
    /// Desborde por encima de la sobrecarga admitida: vuelve a la superficie.
    spill: f64,
    /// Celda por donde vuelve ese desborde.
    outlet: Option<usize>,
}

struct Pipe {
    /// Índice en el motor de cada tramo, de aguas arriba a aguas abajo.
    segments: Vec<usize>,
    /// Altura útil (m); 0 si no es un conducto.
    height: f64,
}

struct Outlet {
    swmm: usize,
    /// Índice en el motor de su único enlace.
    link: usize,
    /// Celda si vuelca al terreno.
    cell: Option<usize>,
    flow: f64,
    /// Volumen a volcar en la próxima ventana (m³).
    pending: f64,
}

/// Máximos y volúmenes de un elemento de la red.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ElementTotals {
    /// Nodo: carga (cota, m). Enlace: caudal (m³/s, en valor absoluto).
    /// Boca: caudal hacia la red (m³/s).
    pub max: f64,
    /// Enlace: llenado máximo (0 a 1). Boca: caudal máximo hacia la superficie.
    pub max2: f64,
    /// Boca: volumen captado. Nodo: volumen perdido por desborde (m³).
    pub volume_in: f64,
    /// Boca: volumen devuelto a la superficie (m³).
    pub volume_out: f64,
}

/// Balance conjunto (m³).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Balance {
    pub rain: f64,
    /// Entradas por los bordes de la superficie.
    pub surface_inflow: f64,
    /// Caudales externos directos a la red.
    pub network_inflow: f64,
    pub infiltration: f64,
    /// Salidas por los bordes de la superficie.
    pub surface_outflow: f64,
    /// Salidas por las descargas de la red que no vuelcan al terreno.
    pub network_outflow: f64,
    /// Desborde de nodos sin comunicación con la superficie.
    pub flooded: f64,
    pub surface_storage: f64,
    pub network_storage: f64,
    /// Agua entregada por un lado que el otro todavía no recibió.
    pub transit: f64,
    /// De la superficie a la red por las bocas.
    pub captured: f64,
    /// De la red a la superficie por las bocas.
    pub surcharged: f64,
    /// De la red a la superficie por las descargas.
    pub discharged: f64,
    pub error: f64,
    /// Error sobre todo lo que entró.
    pub relative_error: f64,
}

pub struct Coupled {
    pub surface: Solver,
    engine: SwmmEngine,
    dt: f64,
    last_dt: f64,
    connections: Vec<Connection>,
    nodes: Vec<Node1d>,
    /// Índice en `nodes` por índice de `Network::nodes`; las descargas, no.
    node_of: Vec<Option<usize>>,
    outlets: Vec<Outlet>,
    links: Vec<Pipe>,
    initial_storage: [f64; 2],
    /// Volumen de cada boca en la última ventana (m³), positivo a la red.
    last_window: Vec<f64>,
    connection_totals: Vec<ElementTotals>,
    node_totals: Vec<ElementTotals>,
    link_totals: Vec<ElementTotals>,
    given: NeumaierSum,
    received: NeumaierSum,
    returned: NeumaierSum,
    returned_applied: NeumaierSum,
    external: NeumaierSum,
    out: NeumaierSum,
    flooded: NeumaierSum,
    discharged: NeumaierSum,
}

impl Coupled {
    /// Escribe `red.inp` en `dir` y abre el motor. `net` en el CRS de la malla.
    pub fn new(
        mut surface: Solver,
        net: &Network,
        layout: &Layout,
        dir: &Path,
        s: Settings,
    ) -> HsResult<Self> {
        let mut dt = s.step_s;
        if !(dt.is_finite() && dt > 0.0) {
            return Err(HsError::InvalidInput(
                "el paso de la red debe ser positivo".into(),
            ));
        }
        dt = dt.min(s.duration_s);
        let options = InpOptions {
            // Margen: el motor no debe terminar antes que la superficie.
            duration_s: s.duration_s + 10.0 * dt + 1.0,
            step_s: dt,
            report_s: s.report_s,
            surcharge: layout
                .connections
                .iter()
                .map(|c| net.nodes[c.node].id)
                .collect(),
            max_segment_m: Some(MAX_SEGMENT),
        };
        std::fs::create_dir_all(dir)?;
        let inp = dir.join("red.inp");
        std::fs::write(&inp, write(net, &options)?)?;
        let mut engine = SwmmEngine::open(&inp, &dir.join("red.rpt"), &dir.join("red.out"))
            .map_err(|e| {
                // El detalle está en el informe del motor.
                let rpt = std::fs::read_to_string(dir.join("red.rpt")).unwrap_or_default();
                let why: Vec<_> = rpt.lines().filter(|l| l.contains("ERROR")).collect();
                HsError::Engine(format!("{e} {}", why.join(" ")))
            })?;
        engine.start(true)?;

        let find = |kind, name: &str| {
            engine
                .index_of(kind, name)
                .ok_or_else(|| HsError::Engine(format!("el motor no reconoce '{name}'")))
        };
        let pipe = |l: &Link| {
            let (n, height) = match &l.kind {
                LinkKind::Conduit(c) => {
                    let h = c.section.height();
                    // En los rectangulares el depósito baja la altura útil.
                    let h = match c.section {
                        Section::Circular { .. } => h,
                        _ => h * (1.0 - c.blockage),
                    };
                    (segments(c, options.max_segment_m), h)
                }
                _ => (1, 0.0),
            };
            let segments = (0..n)
                .map(|k| find(ObjectKind::Link, &segment_name(&l.name, k, n)))
                .collect::<HsResult<Vec<_>>>()?;
            Ok::<_, HsError>(Pipe { segments, height })
        };
        let mut nodes = Vec::new();
        let mut node_of = Vec::new();
        let mut outlets = Vec::new();
        for (k, n) in net.nodes.iter().enumerate() {
            let swmm = find(ObjectKind::Node, &n.name)?;
            if n.is_outfall() {
                node_of.push(None);
                let link = net
                    .links
                    .iter()
                    .find(|l| l.to == n.id)
                    .expect("red validada: toda descarga tiene un enlace que llega");
                outlets.push(Outlet {
                    swmm,
                    link: *pipe(link)?.segments.last().expect("al menos un tramo"),
                    cell: layout
                        .outfalls
                        .iter()
                        .find(|o: &&SurfaceOutfall| o.node == k)
                        .map(|o| o.cell),
                    flow: 0.0,
                    pending: 0.0,
                });
                continue;
            }
            node_of.push(Some(nodes.len()));
            nodes.push(Node1d {
                swmm,
                model: n.clone(),
                head: engine.node_head(swmm),
                trend: 0.0,
                window: 0.0,
                sent: 0.0,
                before: 0.0,
                volume: engine.node_volume(swmm),
                external: 0.0,
                overflow: 0.0,
                spill: 0.0,
                outlet: layout
                    .connections
                    .iter()
                    .find(|c| c.node == k)
                    .map(|c| c.cell),
            });
        }
        let links = net.links.iter().map(pipe).collect::<HsResult<Vec<_>>>()?;
        let touched: Vec<usize> = layout
            .connections
            .iter()
            .map(|c| c.cell)
            .chain(layout.outfalls.iter().map(|o| o.cell))
            .collect();
        surface.watch(&touched);
        let initial_storage = [surface.storage(), engine.storage()];
        Ok(Self {
            last_window: vec![0.0; layout.connections.len()],
            connection_totals: vec![Default::default(); layout.connections.len()],
            node_totals: nodes
                .iter()
                .map(|n| ElementTotals {
                    max: n.head,
                    ..Default::default()
                })
                .collect(),
            link_totals: vec![Default::default(); links.len()],
            surface,
            engine,
            dt,
            last_dt: dt,
            connections: layout.connections.clone(),
            nodes,
            node_of,
            outlets,
            links,
            initial_storage,
            given: Default::default(),
            received: Default::default(),
            returned: Default::default(),
            returned_applied: Default::default(),
            external: Default::default(),
            out: Default::default(),
            flooded: Default::default(),
            discharged: Default::default(),
        })
    }

    /// Avanza hasta `t` exactamente. `tick` se llama después de cada ventana;
    /// para leer el balance tiene que sincronizar la superficie.
    pub fn run_until(&mut self, t: f64, mut tick: impl FnMut(&mut Self)) -> HsResult<()> {
        let from = self.surface.time();
        if t <= from {
            return Ok(());
        }
        // Ventanas iguales que terminan justo en `t`.
        let n = ((t - from) / self.dt * (1.0 - 1e-9)).ceil().max(1.0);
        let dt = (t - from) / n;
        self.engine.set_routing_step(dt)?;
        self.last_dt = dt;
        for k in 1..=n as u64 {
            let end = if k == n as u64 {
                t
            } else {
                from + k as f64 * dt
            };
            self.window(end, dt)?;
            tick(self);
        }
        self.surface.advance_to(t, |_| ())
    }

    fn window(&mut self, end: f64, dt: f64) -> HsResult<()> {
        // Lo que la red devolvió en el paso anterior.
        for o in &mut self.outlets {
            let Some(cell) = o.cell else { continue };
            if o.pending > 0.0 {
                self.returned_applied
                    .add(self.surface.exchange(cell, o.pending));
                o.pending = 0.0;
            }
        }
        for n in &mut self.nodes {
            if let Some(cell) = n.outlet
                && n.spill > 0.0
            {
                self.returned_applied
                    .add(self.surface.exchange(cell, n.spill));
                n.spill = 0.0;
            }
        }
        self.last_window.fill(0.0);
        let start = self.surface.time();
        while self.surface.time() < end {
            let d = self.surface.step(end - self.surface.time());
            self.exchange(d, self.surface.time() - start, dt);
        }
        self.surface.health()?;

        for n in &mut self.nodes {
            let q = n.window / dt;
            n.before = n.sent;
            n.sent = if q.abs() < MIN_FLOW { 0.0 } else { q };
            if n.sent != 0.0 {
                n.window = 0.0;
            }
            self.engine.set_node_lateral_inflow(n.swmm, n.sent)?;
        }
        for o in self.outlets.iter().filter(|o| o.cell.is_some()) {
            let c = o.cell.expect("filtrado");
            let level = if self.surface.free_depth(c) > WET {
                self.surface.bed(c) + self.surface.free_depth(c)
            } else {
                // Por debajo del fondo: rige el tirante crítico.
                self.engine.node_invert(o.swmm) - 1.0
            };
            self.engine.set_outfall_stage(o.swmm, level)?;
        }
        if self.engine.step()?.is_none() {
            return Err(HsError::Engine(
                "la red terminó antes que la superficie".into(),
            ));
        }
        self.collect(dt);
        Ok(())
    }

    /// Intercambio de todas las bocas durante un paso `d` de la superficie, a
    /// `elapsed` segundos del inicio de una ventana de `dt`.
    fn exchange(&mut self, d: f64, elapsed: f64, dt: f64) {
        for (k, c) in self.connections.iter().enumerate() {
            let Some(i) = self.node_of[c.node] else {
                continue;
            };
            let n = &mut self.nodes[i];
            let depth = self.surface.free_depth(c.cell);
            let bed = self.surface.bed(c.cell);
            let cell_area = self.surface.grid().area(c.cell);
            let surface = bed + depth;
            // Nivel del nodo contando lo entregado que todavía no se ve.
            let area = n.model.area_at(n.head - n.model.invert);
            let extra = 0.5 * n.sent * dt + n.window + n.trend * elapsed;
            let head = n.head + extra / area;
            let q = c.opening.discharge(bed, surface, head);
            if q == 0.0 {
                continue;
            }
            let equal = (surface - head).abs() / (1.0 / area + 1.0 / cell_area);
            let v = (q.abs() * d).min(equal);
            let v = if q > 0.0 {
                v.min(depth * cell_area)
            } else {
                -v
            };
            let applied = -self.surface.exchange(c.cell, -v);
            n.window += applied;
            self.given.add(applied);
            self.last_window[k] += applied;
        }
    }

    /// Lee el resultado del paso de la red y actualiza volúmenes.
    fn collect(&mut self, dt: f64) {
        let e = &self.engine;
        let half = 0.5 * dt;
        for (k, n) in self.nodes.iter_mut().enumerate() {
            n.head = e.node_head(n.swmm);
            let volume = e.node_volume(n.swmm);
            // El resto del caudal lateral es el externo de la propia red.
            let external = e.node_lateral_inflow(n.swmm) - n.sent;
            let exchanged = half * (n.before + n.sent);
            self.received.add(exchanged);
            self.external.add(half * (n.external + external));
            n.external = external;
            n.trend = (volume - n.volume - exchanged) / dt;
            n.volume = volume;
            let t = &mut self.node_totals[k];
            t.max = t.max.max(n.head);
            let over = e.node_overflow(n.swmm);
            let v = half * (n.overflow + over);
            n.overflow = over;
            if n.outlet.is_some() {
                n.spill += v;
                self.returned.add(v);
            } else {
                self.flooded.add(v);
                t.volume_in += v;
            }
        }
        for o in &mut self.outlets {
            let q = e.link_flow(o.link);
            let v = half * (o.flow + q);
            o.flow = q;
            if o.cell.is_some() {
                o.pending += v;
                self.returned.add(v);
                self.discharged.add(v);
            } else if v >= 0.0 {
                self.out.add(v);
            } else {
                // Agua que entra desde el cuerpo receptor.
                self.external.add(-v);
            }
        }
        for (p, t) in self.links.iter().zip(&mut self.link_totals) {
            for s in &p.segments {
                t.max = t.max.max(e.link_flow(*s).abs());
                if p.height > 0.0 {
                    t.max2 = t.max2.max(e.link_depth(*s) / p.height);
                }
            }
        }
        for (v, t) in self.last_window.iter().zip(&mut self.connection_totals) {
            t.max = t.max.max(v / dt);
            t.max2 = t.max2.max(-v / dt);
            if *v > 0.0 {
                t.volume_in += v;
            } else {
                t.volume_out -= v;
            }
        }
    }

    /// Caudal hacia la red en la última ventana, por boca (m³/s).
    pub fn connection_flow(&self, k: usize) -> f64 {
        self.last_window[k] / self.last_dt
    }

    pub fn connections(&self) -> &[Connection] {
        &self.connections
    }

    /// Carga por nodo de la red, descargas incluidas (cota, m).
    pub fn node_head(&self, k: usize) -> f64 {
        match self.node_of[k] {
            Some(i) => self.nodes[i].head,
            None => self.engine.node_head(self.outlet_swmm(k)),
        }
    }

    /// Caudal al final del enlace, positivo de `from` a `to` (m³/s).
    pub fn link_flow(&self, k: usize) -> f64 {
        let s = &self.links[k].segments;
        self.engine.link_flow(s[s.len() - 1])
    }

    fn outlet_swmm(&self, k: usize) -> usize {
        let before = self.node_of[..k].iter().filter(|n| n.is_none()).count();
        self.outlets[before].swmm
    }

    pub fn node_totals(&self, k: usize) -> Option<&ElementTotals> {
        self.node_of[k].map(|i| &self.node_totals[i])
    }

    pub fn link_totals(&self, k: usize) -> &ElementTotals {
        &self.link_totals[k]
    }

    pub fn connection_totals(&self, k: usize) -> &ElementTotals {
        &self.connection_totals[k]
    }

    pub fn balance(&self) -> Balance {
        let l = self.surface.ledger();
        let sum = |f: fn(&ElementTotals) -> f64| self.connection_totals.iter().map(f).sum::<f64>();
        let spilled = self.returned.value() - self.discharged.value();
        let mut b = Balance {
            rain: l.total(MassTerm::Precipitation),
            surface_inflow: l.total(MassTerm::BoundaryInflow),
            network_inflow: self.external.value(),
            infiltration: l.total(MassTerm::Infiltration),
            surface_outflow: l.total(MassTerm::BoundaryOutflow),
            network_outflow: self.out.value(),
            flooded: self.flooded.value(),
            surface_storage: self.surface.storage(),
            network_storage: self.engine.storage(),
            transit: (self.given.value() - self.received.value())
                + (self.returned.value() - self.returned_applied.value()),
            captured: sum(|t| t.volume_in),
            surcharged: sum(|t| t.volume_out) + spilled,
            discharged: self.discharged.value(),
            error: 0.0,
            relative_error: 0.0,
        };
        let initial: f64 = self.initial_storage.iter().sum();
        let input = b.rain + b.surface_inflow + b.network_inflow;
        b.error = input + initial
            - (b.infiltration + b.surface_outflow + b.network_outflow + b.flooded)
            - (b.surface_storage + b.network_storage + b.transit);
        b.relative_error = b.error / (input + initial).max(f64::MIN_POSITIVE);
        b
    }

    /// Cierra la red y escribe su informe. Devuelve la superficie y los errores
    /// de continuidad que informa SWMM.
    pub fn finish(mut self) -> HsResult<(Solver, SwmmMassBalance)> {
        let mb = self.engine.end()?;
        self.engine.report()?;
        Ok((self.surface, mb))
    }
}
