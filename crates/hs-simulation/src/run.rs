//! Integración de un modelo y escritura de resultados.

use crate::prepare::{Job, prepare};
use crate::results::{Balance, Field, JOB_FILE, SERIES_FILE, SUMMARY_FILE, Summary};
use hs_core::{HsError, HsResult, mass::MassTerm};
use hs_gis::{Crs, GeoTransform, Raster, write_geotiff};
use hs_surface::{Params, Solver};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

/// Tope de instantes guardados por corrida.
const MAX_FRAMES: f64 = 1000.0;
/// Separación máxima entre filas de la serie temporal (s).
const SERIES_EVERY: f64 = 60.0;
/// Error relativo de volumen a partir del cual se advierte (hoja de ruta).
const BALANCE_LIMIT: f64 = 1e-8;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub time_s: f64,
    pub duration_s: f64,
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
    let clock = std::time::Instant::now();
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
    let p = prepare(job)?;
    let mut s = Solver::new(
        &p.grid,
        Params::default(),
        p.boundaries.clone(),
        p.materials.clone(),
        p.rain.clone(),
    )?;
    std::fs::create_dir_all(out)?;
    let json = |e: serde_json::Error| HsError::InvalidInput(e.to_string());
    std::fs::write(
        out.join(JOB_FILE),
        serde_json::to_vec_pretty(job).map_err(json)?,
    )?;
    started(p.report.active, &p.warnings);

    let maps = Maps {
        out,
        grid: &p.grid,
        crs: p.crs.clone(),
    };
    let mut series = std::io::BufWriter::new(std::fs::File::create(out.join(SERIES_FILE))?);
    write!(
        series,
        "tiempo_s;volumen_m3;lluvia_m3;infiltracion_m3;entrada_m3;salida_m3;error_rel"
    )?;
    for n in &p.boundary_names {
        let n: String = n
            .chars()
            .map(|c| if c == ';' || c.is_control() { ' ' } else { c })
            .collect();
        write!(series, ";salida neta {n} (m3/s)")?;
    }
    writeln!(series)?;

    let rows = (m.output_every_s / SERIES_EVERY).ceil().max(1.0) as usize;
    let mut times = vec![0.0];
    maps.frame(0, &s)?;
    let mut net = vec![0.0; p.boundaries.len()];
    let mut last = 0.0;
    while s.time() < m.duration_s {
        let k = times.len();
        let from = (k - 1) as f64 * m.output_every_s;
        for r in 1..=rows {
            let t = (from + m.output_every_s * r as f64 / rows as f64).min(m.duration_s);
            if t <= s.time() {
                continue;
            }
            // Avisos frecuentes aunque el tramo sea lento.
            let mut notice = std::time::Instant::now();
            while s.time() < t {
                s.step(t - s.time());
                if notice.elapsed().as_millis() >= 500 {
                    notice = std::time::Instant::now();
                    progress(state(&s, m.duration_s));
                }
            }
            s.run_until(t);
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
        maps.frame(k, &s)?;
        times.push(s.time());
        progress(state(&s, m.duration_s));
    }
    series.flush()?;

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
        blocked_cells: p.report.blocked,
        duration_s: m.duration_s,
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
            storage: s.storage(),
            error: l.error(s.storage()),
            relative_error: l.relative_error(s.storage()),
        },
        boundaries: p.boundary_names,
        warnings: p.warnings,
    };
    if summary.balance.relative_error.abs() > BALANCE_LIMIT {
        summary.warnings.push(format!(
            "Error de volumen {:.1e} mayor que el admisible ({BALANCE_LIMIT:.0e}): resultado no confiable.",
            summary.balance.relative_error
        ));
    }
    // Al final y de una vez: su presencia indica una corrida completa.
    let tmp = out.join("resumen.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&summary).map_err(json)?)?;
    std::fs::rename(&tmp, out.join(SUMMARY_FILE))?;
    tracing::info!(out = %out.display(), steps = summary.steps, "corrida 2D terminada");
    Ok(summary)
}

fn state(s: &Solver, duration_s: f64) -> Progress {
    let storage_m3 = s.storage();
    Progress {
        time_s: s.time(),
        duration_s,
        dt_s: s.diagnostics().dt,
        storage_m3,
        relative_error: s.ledger().relative_error(storage_m3),
    }
}

struct Maps<'a> {
    out: &'a Path,
    grid: &'a hs_mesh::Grid,
    crs: Option<Crs>,
}

impl Maps<'_> {
    fn write(&self, f: Field, v: impl Fn(usize) -> f64) -> HsResult<()> {
        let g = self.grid;
        let data = (0..g.len())
            .map(|c| if g.active[c] { v(c) as f32 } else { f32::NAN })
            .collect();
        let geo = GeoTransform::north_up(g.origin[0], g.origin[1], g.dx);
        let r = Raster::new(g.nx, g.ny, geo, self.crs.clone(), data)?;
        write_geotiff(&self.out.join(f.file()), &r)
    }

    fn frame(&self, k: usize, s: &Solver) -> HsResult<()> {
        self.write(Field::Depth(k), |c| s.depth(c))?;
        self.write(Field::VelocityEast(k), |c| s.velocity(c)[0])?;
        self.write(Field::VelocityNorth(k), |c| s.velocity(c)[1])
    }
}
