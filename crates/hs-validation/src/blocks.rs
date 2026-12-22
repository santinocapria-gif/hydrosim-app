//! Celdas de distinto tamaño contra la misma malla con todas finas.
//!
//! El criterio de igualdad con la malla fina se fijó antes de correr los casos
//! y no se cumple; la comparación con la malla toda gruesa se agregó después,
//! para separar el error de las celdas grandes del de los cambios de tamaño.

use crate::ea::{Setup, setup2, setup4, setup5};
use crate::exact::{BOWL, bowl};
use crate::model::{Probe, mass_error, solver};
use crate::{Kind, Outcome, Table, num};
use anyhow::Result;
use hs_mesh::Grid;
use hs_surface::Params;

/// Tirante que marca la llegada del agua (m).
const ARRIVAL: f64 = 0.05;

/// Diferencias de cada punto con la malla fina: nivel máximo (m) y llegada (s).
/// `None`: sólo una de las dos lo moja, o lo cubre con [`ARRIVAL`].
type Gap = Option<[f64; 2]>;

/// Cada cuánto se registran los puntos (s).
const EVERY: f64 = 20.0;

fn gap(fine: &Probe, other: &Probe) -> Gap {
    let level = match (fine.level.max(), other.level.max()) {
        (Some(x), Some(y)) => (x - y).abs(),
        (None, None) => 0.0,
        _ => return None,
    };
    let arrival = |p: &Probe| p.depth.first_above(ARRIVAL);
    match (arrival(fine), arrival(other)) {
        (Some(s), Some(t)) => Some([level, (s - t).abs()]),
        (None, None) => Some([level, 0.0]),
        _ => None,
    }
}

/// Apartamientos admitidos en un punto: 2 cm o 5 % del tirante, y 2 min o 5 %
/// de la llegada.
fn slack(fine: &Probe) -> [f64; 2] {
    let depth = fine.level.max().map_or(0.0, |x| x - fine.bed);
    let arrival = fine.depth.first_above(ARRIVAL).unwrap_or(0.0);
    [(0.05 * depth).max(0.02), (0.05 * arrival).max(120.0)]
}

fn verdict(o: &mut Outcome, what: &str, limit: &str, bad: &[usize], n: usize) {
    o.check(
        what,
        if bad.is_empty() {
            format!("{n} de {n} puntos")
        } else {
            let names: Vec<String> = bad.iter().map(|k| (k + 1).to_string()).collect();
            format!("fuera: {}", names.join(", "))
        },
        limit.into(),
        bad.is_empty() && n > 0,
    );
}

pub fn larger_cells() -> Result<Outcome> {
    let mut o = Outcome::new(
        "bloques",
        "Celdas más grandes donde el detalle no hace falta",
        Kind::Exact,
        "La opción que agranda celdas lejos del contorno, donde el terreno es parejo. En el cuenco
         de Thacker, la mitad del dominio tiene celdas del doble y el agua cruza el cambio de
         tamaño en cada vuelta. En EA 2, EA 4 y EA 5 se compara con la misma malla sin agrandar y,
         para saber cuánto aporta el cambio de tamaño, con una de celdas todas grandes.",
    );
    let half = |g: Grid| {
        let detail: Vec<bool> = (0..g.len()).map(|c| g.center(c)[0] < 0.5 * BOWL).collect();
        g.coarsen(1, f64::INFINITY, &detail)
    };
    let mut e = [0.0; 3];
    for (e, (n, mixed)) in e.iter_mut().zip([(100, false), (200, true), (200, false)]) {
        let (error, mass) = if mixed { bowl(n, half) } else { bowl(n, |g| g) }?;
        *e = error;
        o.mass.push(mass);
    }
    o.at_most(
        "Error en el cuenco, mitad de 200 × 200 y mitad de 100 × 100: no mayor que con todas grandes",
        e[1] * 100.0,
        e[0] * 100.0,
        2,
        "%",
    );
    o.note(&format!(
        "Con todas las celdas finas el error en el cuenco es {} %.",
        num(e[2] * 100.0, 2)
    ));

    let mut t = Table::new(
        "Frente a la malla con todas las celdas finas",
        &[
            "Caso",
            "Celdas (m)",
            "Desnivel admitido (m)",
            "Celdas usadas",
            "Tiempo de cálculo",
            "Mayor diferencia de nivel máximo (m)",
            "Con todas grandes (m)",
            "Mayor diferencia de llegada (min)",
            "Con todas grandes (min)",
        ],
    );
    let cases: [(&str, Setup, f64, u8, f64, f64); 3] = [
        ("EA 2", setup2()?, 20.0, 1, 0.1, 172_800.0),
        ("EA 4", setup4()?, 5.0, 3, 0.1, 18_000.0),
        ("EA 5", setup5()?, 25.0, 2, 1.0, 18_000.0),
    ];
    for (id, mut c, dx, levels, relief, t_end) in cases {
        c.t_end = t_end;
        let fine = c.grid(dx, c.manning)?;
        let mixed = fine.coarsen(levels, relief, &vec![false; fine.len()]);
        let mut timed = |g: &Grid| -> Result<(Vec<Probe>, f64)> {
            let clock = std::time::Instant::now();
            let mut s = solver(g, Params::default(), vec![c.inflow.clone()])?;
            let p = c.probes(&mut s, EVERY)?;
            o.mass.push(mass_error(&s));
            Ok((p, clock.elapsed().as_secs_f64()))
        };
        let (a, slow) = timed(&fine)?;
        let (b, quick) = timed(&mixed)?;
        let big = dx * f64::from(1 << levels);
        let (c, _) = timed(&c.grid(big, c.manning)?)?;
        // Los que moja alguna de las dos primeras.
        let points: Vec<usize> = (0..a.len())
            .filter(|k| a[*k].level.max().is_some() || b[*k].level.max().is_some())
            .collect();
        let gaps =
            |p: &[Probe]| -> Vec<Gap> { points.iter().map(|k| gap(&a[*k], &p[*k])).collect() };
        let (own, coarse) = (gaps(&b), gaps(&c));
        let beyond = |limit: &dyn Fn(usize) -> Gap| -> Vec<usize> {
            (0..points.len())
                .filter(|i| match (own[*i], limit(*i)) {
                    (Some(d), Some(l)) => d[0] > l[0] || d[1] > l[1],
                    (None, Some(_)) => true,
                    (_, None) => false,
                })
                .map(|i| points[i])
                .collect()
        };
        let same = beyond(&|i| Some(slack(&a[points[i]])));
        verdict(
            &mut o,
            &format!("{id}: nivel máximo y llegada como con todas las celdas finas"),
            "± 2 cm o 5 % del tirante; ± 2 min o 5 %",
            &same,
            points.len(),
        );
        // Un milímetro y un registro de margen.
        let worse = beyond(&|i| coarse[i].map(|l| [l[0] + 0.001, l[1] + EVERY]));
        verdict(
            &mut o,
            &format!("{id}: no más lejos de la malla fina que con todas las celdas grandes"),
            "cada punto, + 1 mm y + 20 s",
            &worse,
            points.len(),
        );
        let most = |g: &[Gap], k: usize| g.iter().flatten().map(|d| d[k]).fold(0.0, f64::max);
        let part = mixed.active_cells() as f64 / fine.active_cells() as f64;
        t.rows.push(vec![
            id.into(),
            format!("{} a {}", num(dx, 0), num(big, 0)),
            num(relief, 1),
            format!("{} %", num(100.0 * part, 0)),
            format!("{} %", num(100.0 * quick / slow, 0)),
            num(most(&own, 0), 3),
            num(most(&coarse, 0), 3),
            num(most(&own, 1) / 60.0, 1),
            num(most(&coarse, 1) / 60.0, 1),
        ]);
    }
    o.tables.push(t);
    Ok(o)
}
