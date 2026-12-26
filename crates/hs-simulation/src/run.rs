//! Integración de un modelo y escritura de resultados.

use crate::prepare::{Job, PreparedNetwork, Processor, prepare};
use crate::results::*;
use hs_core::{HsError, HsResult, mass::MassTerm};
use hs_coupling::{Coupled, Settings};
use hs_gis::{Crs, GeoTransform, Raster, write_geotiff};
use hs_surface::{Equations, Params, Solver};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

/// Tope de instantes guardados por corrida.
const MAX_FRAMES: f64 = 1000.0;
/// Separación máxima entre filas de la serie temporal (s).
const SERIES_EVERY: f64 = 60.0;
/// Error relativo de volumen a partir del cual se advierte (hoja de ruta).
const BALANCE_LIMIT: f64 = 1e-8;
/// Número de Froude desde el que la ecuación inercial local deja de ser una
/// buena aproximación.
const INERTIAL_FROUDE: f64 = 0.5;
/// Lo mismo para superficie y red juntas: el criterio de la hoja de ruta, y el
/// valor desde el que el resultado no se considera utilizable.
const JOINT_LIMITS: [f64; 2] = [0.005, 0.02];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub time_s: f64,
    pub duration_s: f64,
    /// Instantes ya guardados y legibles.
    #[serde(default)]
    pub saved: usize,
    pub dt_s: f64,
    pub storage_m3: f64,
    pub relative_error: f64,
}

/// Corre el modelo y escribe en `out` (carpeta nueva). `started` recibe las
/// celdas activas y las advertencias; `progress`, el avance.
pub fn run(
    job: &Job,
    out: &Path,
    started: impl FnOnce(usize, &[String]),
    mut progress: impl FnMut(Progress),
) -> HsResult<Summary> {
    let clock = Instant::now();
    let m = job.surface_model()?;
    if m.duration_s / m.output_every_s > MAX_FRAMES {
        return Err(HsError::InvalidInput(format!(
            "se guardarían más de {MAX_FRAMES} instantes: aumentá el intervalo de salida"
        )));
    }
    if out.join(JOB_FILE).exists() {
        return Err(HsError::InvalidInput(format!(
            "la carpeta {} ya tiene una corrida",
            out.display()
        )));
    }
    let mut p = prepare(job)?;
    let mut solver = Solver::new(
        &p.grid,
        Params {
            equations: m.equations,
            ..Params::default()
        },
        p.boundaries.clone(),
        p.materials.clone(),
        p.rain.clone(),
    )?;
    if job.processor == Processor::Gpu
        && let Err(e) = hs_gpu::accelerate(&mut solver)
    {
        // El resultado es el mismo, sólo tarda más.
        p.warnings
            .push(format!("Se calculó en la CPU, sin la placa de video: {e}."));
    }
    let device = solver.device().map(str::to_string);
    std::fs::create_dir_all(out)?;
    let json = |e: serde_json::Error| HsError::InvalidInput(e.to_string());
    std::fs::write(
        out.join(JOB_FILE),
        serde_json::to_vec_pretty(job).map_err(json)?,
    )?;
    let mut e = match &p.network {
        None => Engine::Surface(Box::new(solver)),
        Some(n) => Engine::Coupled(Box::new(Coupled::new(
            solver,
            &n.network,
            &n.layout,
            out,
            Settings {
                duration_s: m.duration_s,
                step_s: n.step_s,
                report_s: m.output_every_s.clamp(1.0, SERIES_EVERY),
            },
        )?)),
    };
    let mut network_series = p
        .network
        .as_ref()
        .map(|n| NetworkSeries::create(out, n))
        .transpose()?;
    let maps = Maps {
        out,
        grid: &p.grid,
        crs: p.crs.clone(),
    };
    maps.write(Field::Bed, |c| p.grid.z[c])?;
    started(p.report.active, &p.warnings);

    let mut series = std::io::BufWriter::new(std::fs::File::create(out.join(SERIES_FILE))?);
    write!(
        series,
        "tiempo_s;volumen_m3;lluvia_m3;infiltracion_m3;entrada_m3;salida_m3;error_rel"
    )?;
    for n in &p.boundary_names {
        write!(series, ";salida neta {} (m3/s)", column(n))?;
    }
    writeln!(series)?;

    let rows = (m.output_every_s / SERIES_EVERY).ceil().max(1.0) as usize;
    let mut times = vec![0.0];
    maps.frame(0, e.surface())?;
    progress(e.progress().within(m.duration_s, 1));
    let mut pace = Pace::new(e.progress());
    let mut net = vec![0.0; p.boundaries.len()];
    let mut last = 0.0;
    while e.surface().time() < m.duration_s {
        let k = times.len();
        let from = (k - 1) as f64 * m.output_every_s;
        for r in 1..=rows {
            let mut t = from + m.output_every_s * r as f64 / rows as f64;
            // Sin un instante de más por el redondeo de los múltiplos.
            if t > m.duration_s - 1e-6 * m.output_every_s {
                t = m.duration_s;
            }
            if t <= e.surface().time() {
                continue;
            }
            e.run_until(t, &mut pace, |x| progress(x.within(m.duration_s, k)))?;
            if let (Engine::Coupled(c), Some(w)) = (&e, &mut network_series) {
                w.row(t, c)?;
            }
            let s = e.surface();
            let l = s.ledger();
            write!(
                series,
                "{t};{};{};{};{};{};{:e}",
                s.storage(),
                l.total(MassTerm::Precipitation),
                l.total(MassTerm::Infiltration),
                l.total(MassTerm::BoundaryInflow),
                l.total(MassTerm::BoundaryOutflow),
                l.relative_error(s.storage())
            )?;
            for (b, old) in net.iter_mut().enumerate() {
                let [i, o] = s.boundary_volume(b);
                write!(series, ";{}", (o - i - *old) / (t - last))?;
                *old = o - i;
            }
            writeln!(series)?;
            last = t;
            if !s.storage().is_finite() {
                return Err(HsError::Engine(format!(
                    "la solución dejó de ser finita en t = {t} s"
                )));
            }
        }
        maps.frame(k, e.surface())?;
        series.flush()?;
        if let Some(w) = &mut network_series {
            w.flush()?;
        }
        times.push(e.surface().time());
        progress(e.progress().within(m.duration_s, times.len()));
    }
    let (s, network) = match (e, &p.network) {
        (Engine::Coupled(c), Some(n)) => {
            let (s, r) = network_summary(*c, n)?;
            (s, Some(r))
        }
        (Engine::Coupled(_), None) => unreachable!("sólo se acopla con una red"),
        (Engine::Surface(s), _) => (*s, None),
    };

    let x = s.extremes();
    maps.write(Field::MaxDepth, |c| x.depth[c])?;
    maps.write(Field::MaxSpeed, |c| x.speed[c])?;
    maps.write(Field::MaxDepthSpeed, |c| x.depth_speed[c])?;
    maps.write(Field::Arrival, |c| x.arrival[c])?;
    let (l, d) = (s.ledger(), s.diagnostics());
    let max = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
    let mut summary = Summary {
        model: m.name.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        finished_utc: chrono::Utc::now(),
        wall_s: clock.elapsed().as_secs_f64(),
        cell_size: m.cell_size,
        active_cells: p.report.active,
        uniform_cells: m.coarsening.map(|_| p.report.uniform),
        blocked_cells: p.report.blocked,
        duration_s: m.duration_s,
        equations: m.equations,
        device,
        times,
        steps: d.steps,
        dt_min: d.dt_min,
        max_depth: max(&x.depth),
        max_speed: max(&x.speed),
        max_froude: d.max_froude,
        balance: Balance {
            rain: l.total(MassTerm::Precipitation),
            inflow: l.total(MassTerm::BoundaryInflow),
            infiltration: l.total(MassTerm::Infiltration),
            outflow: l.total(MassTerm::BoundaryOutflow),
            from_network: l.total(MassTerm::NetworkInflow),
            to_network: l.total(MassTerm::NetworkOutflow),
            storage: s.storage(),
            error: l.error(s.storage()),
            relative_error: l.relative_error(s.storage()),
        },
        boundaries: p.boundary_names,
        network,
        warnings: p.warnings,
    };
    if summary.balance.relative_error.abs() > BALANCE_LIMIT {
        summary.warnings.push(format!(
            "Error de volumen {:.1e} mayor que el admisible ({BALANCE_LIMIT:.0e}): resultado no confiable.",
            summary.balance.relative_error
        ));
    }
    if m.equations == Equations::LocalInertial {
        summary.warnings.push(inertial_warning(&s));
    }
    let above = s.diagnostics().above_curve_m;
    if above > 0.0 {
        summary.warnings.push(format!(
            "El agua superó en {above:.2} m el último nivel de una curva nivel–caudal: desde ahí se usó el último caudal. Extendé la curva."
        ));
    }
    if let Some(n) = &summary.network {
        summary.warnings.extend(network_warnings(n));
    }
    // Al final y de una vez: su presencia indica una corrida completa.
    let tmp = out.join("resumen.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&summary).map_err(json)?)?;
    std::fs::rename(&tmp, out.join(SUMMARY_FILE))?;
    tracing::info!(out = %out.display(), steps = summary.steps, "corrida 2D terminada");
    Ok(summary)
}

/// Superficie sola o acoplada con la red.
enum Engine {
    Surface(Box<Solver>),
    Coupled(Box<Coupled>),
}

impl Engine {
    fn surface(&self) -> &Solver {
        match self {
            Self::Surface(s) => s,
            Self::Coupled(c) => &c.surface,
        }
    }

    fn progress(&self) -> Progress {
        match self {
            Self::Surface(s) => Progress::of(s),
            Self::Coupled(c) => Progress::joint(c),
        }
    }

    /// Avisa cada medio segundo de reloj aunque el tramo sea lento.
    fn run_until(
        &mut self,
        t: f64,
        pace: &mut Pace,
        mut tick: impl FnMut(Progress),
    ) -> HsResult<()> {
        match self {
            Self::Surface(s) => s.advance_to(t, |s| {
                if let Some(measure) = pace.due() {
                    if measure {
                        s.sync();
                        pace.measured(Progress::of(s));
                    }
                    tick(pace.at(s));
                }
            }),
            Self::Coupled(c) => c.run_until(t, |c| {
                if let Some(measure) = pace.due() {
                    if measure {
                        c.surface.sync();
                        pace.measured(Progress::joint(c));
                    }
                    tick(pace.at(&c.surface));
                }
            }),
        }
    }
}

/// Cuándo avisar el avance. El volumen de agua y su error necesitan traer todo
/// el estado de la placa de video: se miden cada tanto, para que eso no ocupe
/// más de un 2 % del tiempo.
struct Pace {
    told: Instant,
    measured: Instant,
    /// Lo que tardó la última medición.
    cost: Duration,
    shown: Progress,
}

impl Pace {
    const EVERY: Duration = Duration::from_millis(500);
    const SHARE: u32 = 50;

    fn new(shown: Progress) -> Self {
        let now = Instant::now();
        Self {
            told: now,
            measured: now,
            cost: Duration::ZERO,
            shown,
        }
    }

    /// `None` si todavía no toca avisar; si toca, si además hay que medir.
    fn due(&mut self) -> Option<bool> {
        if self.told.elapsed() < Self::EVERY {
            return None;
        }
        self.told = Instant::now();
        Some(self.measured.elapsed() >= Self::SHARE * self.cost)
    }

    fn measured(&mut self, p: Progress) {
        self.cost = self.told.elapsed();
        self.measured = Instant::now();
        self.shown = p;
    }

    /// La última medición, con el tiempo de ahora.
    fn at(&self, s: &Solver) -> Progress {
        Progress {
            time_s: s.time(),
            dt_s: s.diagnostics().dt,
            ..self.shown
        }
    }
}

impl Progress {
    fn of(s: &Solver) -> Self {
        let storage_m3 = s.storage();
        Self {
            time_s: s.time(),
            duration_s: 0.0,
            saved: 0,
            dt_s: s.diagnostics().dt,
            storage_m3,
            relative_error: s.ledger().relative_error(storage_m3),
        }
    }

    fn joint(c: &Coupled) -> Self {
        let b = c.balance();
        Self {
            storage_m3: b.surface_storage + b.network_storage,
            relative_error: b.relative_error,
            ..Self::of(&c.surface)
        }
    }

    fn within(self, duration_s: f64, saved: usize) -> Self {
        Self {
            duration_s,
            saved,
            ..self
        }
    }
}

/// Nombre apto para encabezado de columna.
fn column(n: &str) -> String {
    n.chars()
        .map(|c| if c == ';' || c.is_control() { ' ' } else { c })
        .collect()
}

type Csv = std::io::BufWriter<std::fs::File>;

/// Tablas por elemento de la red.
struct NetworkSeries {
    levels: Csv,
    flows: Csv,
    exchange: Csv,
    /// Volumen neto de cada boca en la fila anterior (m³).
    before: Vec<f64>,
    last: f64,
    nodes: usize,
    links: usize,
}

impl NetworkSeries {
    fn create(out: &Path, n: &PreparedNetwork) -> HsResult<Self> {
        let open = |file: &str, names: &mut dyn Iterator<Item = &String>| -> HsResult<Csv> {
            let mut w = Csv::new(std::fs::File::create(out.join(file))?);
            write!(w, "tiempo_s")?;
            for n in names {
                write!(w, ";{}", column(n))?;
            }
            writeln!(w)?;
            Ok(w)
        };
        let (net, c) = (&n.network, &n.layout.connections);
        Ok(Self {
            levels: open(LEVELS_FILE, &mut net.nodes.iter().map(|k| &k.name))?,
            flows: open(FLOWS_FILE, &mut net.links.iter().map(|k| &k.name))?,
            exchange: open(EXCHANGE_FILE, &mut c.iter().map(|k| &k.name))?,
            before: vec![0.0; c.len()],
            last: 0.0,
            nodes: net.nodes.len(),
            links: net.links.len(),
        })
    }

    /// Niveles y caudales en `t`; intercambio medio desde la fila anterior.
    fn row(&mut self, t: f64, c: &Coupled) -> HsResult<()> {
        let line = |w: &mut Csv, v: &mut dyn Iterator<Item = f64>| -> HsResult<()> {
            write!(w, "{t}")?;
            for v in v {
                write!(w, ";{v}")?;
            }
            writeln!(w)?;
            Ok(())
        };
        line(
            &mut self.levels,
            &mut (0..self.nodes).map(|k| c.node_head(k)),
        )?;
        line(
            &mut self.flows,
            &mut (0..self.links).map(|k| c.link_flow(k)),
        )?;
        let dt = t - self.last;
        line(
            &mut self.exchange,
            &mut self.before.iter_mut().enumerate().map(|(k, old)| {
                let x = c.connection_totals(k);
                let net = x.volume_in - x.volume_out;
                let q = (net - *old) / dt;
                *old = net;
                q
            }),
        )?;
        self.last = t;
        Ok(())
    }

    fn flush(&mut self) -> HsResult<()> {
        for w in [&mut self.levels, &mut self.flows, &mut self.exchange] {
            w.flush()?;
        }
        Ok(())
    }
}

/// Cierra el motor de la red y arma su resumen.
fn network_summary(c: Coupled, n: &PreparedNetwork) -> HsResult<(Solver, NetworkSummary)> {
    let b = c.balance();
    let balance = JointBalance {
        rain: b.rain,
        surface_inflow: b.surface_inflow,
        network_inflow: b.network_inflow,
        infiltration: b.infiltration,
        surface_outflow: b.surface_outflow,
        network_outflow: b.network_outflow,
        flooded: b.flooded,
        surface_storage: b.surface_storage,
        network_storage: b.network_storage,
        transit: b.transit,
        captured: b.captured,
        surcharged: b.surcharged,
        discharged: b.discharged,
        error: b.error,
        relative_error: b.relative_error,
    };
    let net = &n.network;
    let nodes = net
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(k, node)| {
            let t = c.node_totals(k)?;
            Some(NodeResult {
                name: node.name.clone(),
                invert: node.invert,
                rim: node.rim()?,
                max_level: t.max,
                flooded: t.volume_in,
            })
        })
        .collect();
    let links = net
        .links
        .iter()
        .enumerate()
        .map(|(k, l)| {
            let t = c.link_totals(k);
            let conduit = matches!(l.kind, hs_model::network::LinkKind::Conduit(_));
            LinkResult {
                name: l.name.clone(),
                max_flow: t.max,
                max_fill: conduit.then_some(t.max2),
            }
        })
        .collect();
    let openings = c
        .connections()
        .iter()
        .enumerate()
        .map(|(k, o)| {
            let t = c.connection_totals(k);
            OpeningResult {
                name: o.name.clone(),
                max_in: t.max,
                max_out: t.max2,
                captured: t.volume_in,
                returned: t.volume_out,
            }
        })
        .collect();
    let (s, mb) = c.finish()?;
    Ok((
        s,
        NetworkSummary {
            name: net.name.clone(),
            step_s: n.step_s,
            balance,
            swmm_continuity_pct: mb.flow_routing_pct as f64,
            nodes,
            links,
            openings,
        },
    ))
}

fn inertial_warning(s: &Solver) -> String {
    let x = s.extremes();
    let wet = x.depth.iter().filter(|h| **h >= hs_surface::FROUDE_DEPTH);
    let wet = wet.count().max(1);
    let fast = x.froude.iter().filter(|f| **f > INERTIAL_FROUDE).count();
    let share = 100.0 * fast as f64 / wet as f64;
    let mut out = "Ecuaciones simplificadas (inercial local): resultado aproximado.".to_string();
    if share >= 0.5 {
        out += &format!(
            " En el {share:.0} % del área mojada el flujo fue rápido (Froude mayor que {INERTIAL_FROUDE}) y esta ecuación no lo representa bien: ahí usá las completas."
        );
    }
    out
}

fn network_warnings(n: &NetworkSummary) -> Vec<String> {
    let mut out = Vec::new();
    let e = n.balance.relative_error.abs();
    if e > JOINT_LIMITS[1] || e.is_nan() {
        out.push(format!(
            "Error de volumen de superficie y red: {:.2} %. Resultado no confiable: probá con un paso de red menor.",
            100.0 * e
        ));
    } else if e > JOINT_LIMITS[0] {
        out.push(format!(
            "Error de volumen de superficie y red: {:.2} %, mayor que el {:.1} % admisible.",
            100.0 * e,
            100.0 * JOINT_LIMITS[0]
        ));
    }
    // Menos de un litro es residuo numérico.
    if n.balance.flooded > 1e-3 {
        let who: Vec<_> = n
            .nodes
            .iter()
            .filter(|k| k.flooded > 1e-3)
            .map(|k| k.name.as_str())
            .collect();
        out.push(format!(
            "{:.1} m³ rebalsaron de nodos sin comunicación con la superficie y salieron del modelo: {}.",
            n.balance.flooded,
            who.join(", ")
        ));
    }
    out
}

struct Maps<'a> {
    out: &'a Path,
    grid: &'a hs_mesh::Grid,
    crs: Option<Crs>,
}

impl Maps<'_> {
    fn raster(&self, v: impl Fn(usize) -> f64) -> HsResult<Raster> {
        let g = self.grid;
        let data = g.raster(|c| v(c) as f32);
        let geo = GeoTransform::north_up(g.origin[0], g.origin[1], g.dx);
        Raster::new(g.nx, g.ny, geo, self.crs.clone(), data)
    }

    fn save(&self, f: Field, r: &Raster) -> HsResult<()> {
        write_geotiff(&self.out.join(f.file()), r)
    }

    fn write(&self, f: Field, v: impl Fn(usize) -> f64) -> HsResult<()> {
        self.save(f, &self.raster(v)?)
    }

    fn frame(&self, k: usize, s: &Solver) -> HsResult<()> {
        let maps = [
            (Field::Depth(k), self.raster(|c| s.depth(c))?),
            (Field::VelocityEast(k), self.raster(|c| s.velocity(c)[0])?),
            (Field::VelocityNorth(k), self.raster(|c| s.velocity(c)[1])?),
        ];
        // Comprimir es lo que más tarda: los tres a la vez.
        maps.par_iter().try_for_each(|(f, r)| self.save(*f, r))
    }
}
