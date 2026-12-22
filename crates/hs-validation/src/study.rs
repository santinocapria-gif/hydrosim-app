//! Convergencia de malla y sensibilidad, sobre el valle del caso EA 5.

use crate::ea::{Setup, setup5};
use crate::model::{Probe, mass_error};
use crate::{Kind, Outcome, Table, num};
use anyhow::Result;
use hs_surface::{Boundary, Order, Params, TimeSeries};

/// Alcanza para que pase la crecida por todos los puntos (s).
const T_END: f64 = 14_400.0;

struct Run {
    probes: Vec<Probe>,
    /// Área que llegó a tener más de 10 cm (km²).
    area: f64,
    mass: f64,
}

fn run(c: &Setup, dx: f64, manning: f64, p: Params) -> Result<Run> {
    let mut s = c.solver(dx, manning, p)?;
    let probes = c.probes(&mut s, 30.0)?;
    let wet = s.extremes().depth.iter().filter(|h| **h > 0.1).count();
    Ok(Run {
        probes,
        area: wet as f64 * dx * dx / 1e6,
        mass: mass_error(&s),
    })
}

fn case() -> Result<Setup> {
    Ok(Setup {
        t_end: T_END,
        ..setup5()?
    })
}

fn peak(p: &Probe) -> f64 {
    p.level.max().unwrap_or(f64::NAN)
}

fn arrival(p: &Probe) -> f64 {
    p.depth.first_above(0.05).unwrap_or(f64::NAN) / 60.0
}

/// Diferencia media en los puntos; inválida si alguno queda seco.
fn mean_abs(a: &Run, b: &Run, f: impl Fn(&Probe) -> f64) -> f64 {
    let v: Vec<f64> = a
        .probes
        .iter()
        .zip(&b.probes)
        .map(|(a, b)| (f(a) - f(b)).abs())
        .collect();
    v.iter().sum::<f64>() / v.len() as f64
}

pub fn convergence() -> Result<Outcome> {
    let mut o = Outcome::new(
        "convergencia",
        "Tamaño de celda en un valle real",
        Kind::Study,
        "El caso EA 5 con celdas de 100 a 12,5 m sobre un terreno de 10 m. Muestra cuánto cambian
         los resultados sólo por la malla. Primeras 4 h.",
    );
    let c = case()?;
    let sizes = [100.0, 50.0, 25.0, 12.5];
    let runs: Vec<Run> = sizes
        .iter()
        .map(|dx| run(&c, *dx, c.manning, Params::default()))
        .collect::<Result<_>>()?;
    let finest = &runs[3];
    let mut t = Table::new(
        "Diferencia media con la malla de 12,5 m, en los siete puntos",
        &[
            "Celda (m)",
            "Nivel máximo (m)",
            "Tirante máximo (m)",
            "Llegada (min)",
            "Área inundada (km²)",
        ],
    );
    let depth = |p: &Probe| p.depth.max().unwrap_or(f64::NAN);
    let mut e = Vec::new();
    for (dx, r) in sizes.iter().zip(&runs) {
        o.mass.push(r.mass);
        let d = mean_abs(r, finest, peak);
        e.push(d);
        let last = *dx == 12.5;
        let show = |v: f64, n: usize| if last { "—".into() } else { num(v, n) };
        t.rows.push(vec![
            num(*dx, 1),
            show(d, 2),
            show(mean_abs(r, finest, depth), 2),
            show(mean_abs(r, finest, arrival), 1),
            num(r.area, 2),
        ]);
    }
    o.tables.push(t);
    let mut t = Table::new(
        "Nivel máximo por punto (m)",
        &["Punto", "100 m", "50 m", "25 m", "12,5 m"],
    );
    for k in 0..finest.probes.len() {
        let mut row = vec![(k + 1).to_string()];
        row.extend(runs.iter().map(|r| num(peak(&r.probes[k]), 2)));
        t.rows.push(row);
    }
    o.tables.push(t);
    o.check(
        "La diferencia con la malla más fina baja al refinar",
        format!("{} → {} → {} m", num(e[0], 2), num(e[1], 2), num(e[2], 2)),
        "decreciente".into(),
        e[0] > e[1] && e[1] > e[2],
    );
    Ok(o)
}

pub fn sensitivity() -> Result<Outcome> {
    let mut o = Outcome::new(
        "sensibilidad",
        "Qué datos y parámetros pesan más",
        Kind::Study,
        "El caso EA 5 con celdas de 50 m, cambiando una cosa por vez. Primeras 4 h.",
    );
    let c = case()?;
    let base = Params::default();
    let reference = run(&c, 50.0, c.manning, base)?;
    let scaled = |f: f64| -> Result<Setup> {
        let mut s = case()?;
        if let Boundary::Discharge(q) = &c.inflow {
            let points = q.points.iter().map(|p| (p.0, p.1 * f)).collect();
            s.inflow = Boundary::Discharge(TimeSeries::new(points)?);
        }
        Ok(s)
    };
    let (more, less) = (scaled(1.2)?, scaled(0.8)?);
    let n = c.manning;
    let first = Params {
        order: Order::First,
        ..base
    };
    let small = Params {
        courant: 0.2,
        ..base
    };
    let dry = Params {
        h_dry: 1e-3,
        ..base
    };
    let variants: [(&str, &Setup, f64, Params); 7] = [
        ("Manning +20 %", &c, n * 1.2, base),
        ("Manning −20 %", &c, n * 0.8, base),
        ("Caudal +20 %", &more, n, base),
        ("Caudal −20 %", &less, n, base),
        ("Esquema de primer orden", &c, n, first),
        ("Paso de tiempo a la mitad (Courant 0,2)", &c, n, small),
        ("Umbral seco de 1 mm (base: 0,01 mm)", &c, n, dry),
    ];
    let mut t = Table::new(
        "Cambio medio respecto de la corrida base, en los siete puntos",
        &[
            "Cambio",
            "Nivel máximo (m)",
            "Llegada (min)",
            "Área inundada",
        ],
    );
    let mut rows = Vec::new();
    for (name, c, n, p) in variants {
        let r = run(c, 50.0, n, p)?;
        o.mass.push(r.mass);
        let d = mean_abs(&r, &reference, peak);
        rows.push(d);
        t.rows.push(vec![
            name.into(),
            num(d, 3),
            num(mean_abs(&r, &reference, arrival), 1),
            format!("{} %", num((r.area / reference.area - 1.0) * 100.0, 1)),
        ]);
    }
    o.tables.push(t);
    let numerical = rows[5].max(rows[6]);
    let physical = rows[..4].iter().copied().fold(f64::INFINITY, f64::min);
    o.check(
        "El paso de tiempo y el umbral seco pesan menos que cualquier dato de entrada",
        format!("{} m contra {} m", num(numerical, 3), num(physical, 3)),
        "menos de un décimo".into(),
        numerical < 0.1 * physical,
    );
    Ok(o)
}
