//! Casos de la Environment Agency (Néelz y Pender, 2013, informe SC120002),
//! comparados con otros motores.
//!
//! No hay solución exacta: se pide que HYDROSIM no se aparte del grupo más de
//! lo que se aparta alguno de sus integrantes. Los criterios se fijaron antes
//! de correr los casos.

use crate::model::{Probe, mass_error, run, solver};
use crate::series::{Series, median, rmse_to_median};
use crate::svg::{Chart, Panel, render};
use crate::{Kind, Outcome, Table, data, num};
use anyhow::{Context, Result};
use hs_gis::Raster;
use hs_mesh::{Grid, MeshInput, build};
use hs_model::vector::Geometry;
use hs_surface::{Boundary, Equations, Params, Solver};
use std::collections::BTreeMap;

/// Ecuaciones simplificadas: se informa, pero no integra el grupo.
const SIMPLIFIED: &str = "lisflood-acc";
/// Diferencia por debajo de la cual no se distingue entre motores (m).
const FLOOR: f64 = 0.01;

pub fn engine_label(key: &str) -> &str {
    match key {
        "hecras" => "HEC-RAS 7.0.1 (SWE-ELM)",
        "hecras-em" => "HEC-RAS 7.0.1 (SWE-EM)",
        "lisflood-fv1" => "LISFLOOD-FP 8.3 (FV1)",
        "lisflood-dg2" => "LISFLOOD-FP 8.3 (DG2)",
        SIMPLIFIED => "LISFLOOD-FP 8.3 (inercial)",
        "telemac" => "TELEMAC-2D 9.1.1",
        "anuga" => "ANUGA 4.0.1",
        k => k,
    }
}

/// Un caso listo para correr a cualquier tamaño de celda.
pub struct Setup {
    pub dem: Raster,
    pub domain: Option<Geometry>,
    /// Línea o zona del contorno por la que entra el agua.
    pub line: Geometry,
    pub inflow: Boundary,
    pub manning: f64,
    /// Nivel inicial; `None` = seco.
    pub level: Option<f64>,
    pub points: Vec<[f64; 2]>,
    pub t_end: f64,
}

impl Setup {
    /// Malla con el mismo código que usa la aplicación.
    pub fn grid(&self, dx: f64, manning: f64) -> Result<Grid> {
        let (g, report) = build(&MeshInput {
            dem: &self.dem,
            cell_size: dx,
            domain: self.domain.as_ref(),
            buildings: vec![],
            crests: vec![],
            manning: vec![manning],
            default_material: 0,
            zones: vec![],
            boundaries: vec![&self.line],
            perimeter: false,
            coarsen: None,
        })?;
        anyhow::ensure!(report.faces[0] > 0, "el borde de entrada no toca la malla");
        Ok(g)
    }

    pub fn solver(&self, dx: f64, manning: f64, p: Params) -> Result<Solver> {
        let g = self.grid(dx, manning)?;
        let mut s = solver(&g, p, vec![self.inflow.clone()])?;
        if let Some(l) = self.level {
            s.set_state(|c| [(l - g.z[c]).max(0.0), 0.0, 0.0]);
        }
        Ok(s)
    }

    pub fn probes(&self, s: &mut Solver, every: f64) -> Result<Vec<Probe>> {
        run(s, &self.points, self.t_end, every)
            .into_iter()
            .collect::<Option<_>>()
            .context("un punto de control cae fuera de la malla")
    }
}

fn rectangle(x: f64, y: f64) -> Geometry {
    Geometry::Polygon {
        exterior: vec![[0.0, 0.0, 0.0], [x, 0.0, 0.0], [x, y, 0.0], [0.0, y, 0.0]],
        holes: vec![],
    }
}

fn line(a: [f64; 2], b: [f64; 2]) -> Geometry {
    Geometry::LineString(vec![[a[0], a[1], 0.0], [b[0], b[1], 0.0]])
}

fn file(test: &str, name: &str) -> std::path::PathBuf {
    data::data(test).join(name)
}

pub fn setup1() -> Result<Setup> {
    Ok(Setup {
        dem: data::raster(&file("ea1", "terrain.tif"))?,
        domain: Some(rectangle(700.0, 100.0)),
        // Se corre hacia afuera para no tomar las paredes norte y sur.
        line: line([-8.0, 0.0], [-8.0, 100.0]),
        inflow: Boundary::Stage(data::minutes(&file("ea1", "boundary_level.csv"))?),
        manning: 0.03,
        level: Some(9.7),
        points: data::points(&file("ea1", "output_points.csv"))?,
        t_end: 72_000.0,
    })
}

pub fn setup2() -> Result<Setup> {
    Ok(Setup {
        dem: data::raster(&file("ea2", "terrain.tif"))?,
        domain: Some(rectangle(2000.0, 2000.0)),
        line: line([-15.0, 1900.0], [-15.0, 2000.0]),
        inflow: Boundary::Discharge(data::minutes(&file("ea2", "inflow.csv"))?),
        manning: 0.03,
        level: None,
        points: data::points(&file("ea2", "output_points.csv"))?,
        t_end: 172_800.0,
    })
}

pub fn setup4() -> Result<Setup> {
    Ok(Setup {
        dem: data::flat(1000.0, 2000.0, 5.0)?,
        domain: None,
        line: line([-4.0, 990.0], [-4.0, 1010.0]),
        inflow: Boundary::Discharge(data::minutes(&file("ea4", "inflow.csv"))?),
        manning: 0.05,
        level: None,
        points: data::points(&file("ea4", "output_points.csv"))?,
        t_end: 18_000.0,
    })
}

pub fn setup5() -> Result<Setup> {
    let (_, rows) = data::table(&file("ea5", "active_area.csv"))?;
    Ok(Setup {
        dem: data::raster(&file("ea5", "terrain.tif"))?,
        domain: Some(Geometry::Polygon {
            exterior: rows.iter().map(|r| [r[0], r[1], 0.0]).collect(),
            holes: vec![],
        }),
        // La línea de entrada está 16 m adentro del contorno: con celdas
        // chicas no lo toca. Este rectángulo la ensancha 90 m a cada lado.
        line: Geometry::Polygon {
            exterior: [
                [232_531.0, 830_416.0],
                [232_721.0, 830_226.0],
                [232_849.0, 830_354.0],
                [232_659.0, 830_544.0],
            ]
            .map(|p| [p[0], p[1], 0.0])
            .to_vec(),
            holes: vec![],
        },
        inflow: Boundary::Discharge(data::minutes(&file("ea5", "inflow.csv"))?),
        manning: 0.04,
        level: None,
        points: data::points(&file("ea5", "output_points.csv"))?,
        t_end: 108_000.0,
    })
}

type Engines = BTreeMap<String, Vec<Series>>;

fn range(v: &[f64]) -> (f64, f64) {
    v.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| {
            (a.min(*x), b.max(*x))
        })
}

/// Compara cada punto con el grupo: apartamiento de la mediana y nivel máximo.
fn against_engines(o: &mut Outcome, probes: &[Probe], engines: &Engines) {
    let mut t = Table::new(
        "Niveles por punto (m)",
        &[
            "Punto",
            "Máximo HYDROSIM",
            "Máximo de los otros",
            "Apartamiento de HYDROSIM",
            "Mayor apartamiento de otro motor",
        ],
    );
    let (mut far, mut high) = (Vec::new(), Vec::new());
    let mut dry = Vec::new();
    for (k, p) in probes.iter().enumerate() {
        let name = (k + 1).to_string();
        let group: Vec<(&String, &Series)> = engines
            .iter()
            .filter(|(e, _)| *e != SIMPLIFIED)
            .map(|(e, s)| (e, &s[k]))
            .collect();
        let wet: Vec<f64> = group.iter().filter_map(|(_, s)| s.max()).collect();
        let ours = p.level.max();
        let agree_dry = wet.len() < group.len() - wet.len();
        if agree_dry {
            // La mayoría lo da seco.
            dry.push((name, ours.is_none() || p.depth.max().unwrap_or(0.0) < FLOOR));
            continue;
        }
        let all: Vec<&Series> = group.iter().map(|g| g.1).collect();
        let times = &all
            .iter()
            .max_by_key(|s| s.t.len())
            .map(|s| s.t.clone())
            .unwrap_or_default();
        let own = rmse_to_median(&p.level, &all, times);
        let worst = (0..all.len())
            .filter_map(|j| {
                let mut rest = all.clone();
                let a = rest.remove(j);
                Some((rmse_to_median(a, &rest, times)?, group[j].0))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let (lo, hi) = range(&wet);
        let (Some(own), Some((worst, who)), Some(peak)) = (own, worst, ours) else {
            far.push(name.clone());
            high.push(name.clone());
            t.rows.push(vec![
                name,
                "seco".into(),
                format!("{} a {}", num(lo, 2), num(hi, 2)),
                "—".into(),
                "—".into(),
            ]);
            continue;
        };
        if own > worst.max(FLOOR) {
            far.push(name.clone());
        }
        // 2 cm, o 5 % del tirante máximo si es mayor.
        let slack = (0.05 * (median(wet.clone()).unwrap_or(peak) - p.bed)).max(0.02);
        if peak < lo - slack || peak > hi + slack {
            high.push(name.clone());
        }
        t.rows.push(vec![
            name,
            num(peak, 3),
            format!("{} a {}", num(lo, 3), num(hi, 3)),
            num(own, 3),
            format!("{} ({})", num(worst, 3), engine_label(who)),
        ]);
    }
    let n = t.rows.len();
    let count = |bad: &[String]| match bad.len() {
        0 => format!("{n} de {n} puntos"),
        b => format!("{} de {n} puntos (fuera: {})", n - b, bad.join(", ")),
    };
    o.check(
        "Apartamiento del grupo no mayor que el del motor más apartado (mínimo 1 cm)",
        count(&far),
        "todos los puntos".into(),
        far.is_empty(),
    );
    o.check(
        "Nivel máximo dentro del rango de los otros (± 2 cm o 5 % del tirante)",
        count(&high),
        "todos los puntos".into(),
        high.is_empty(),
    );
    if !dry.is_empty() {
        let bad: Vec<_> = dry.iter().filter(|d| !d.1).map(|d| d.0.clone()).collect();
        o.check(
            "Puntos que la mayoría da secos",
            if bad.is_empty() {
                format!("{} secos", dry.len())
            } else {
                format!("mojados: {}", bad.join(", "))
            },
            "secos (menos de 1 cm)".into(),
            bad.is_empty(),
        );
    }
    o.tables.push(t);
}

/// Llegada del agua a cada punto: primer instante con `depth` metros.
fn arrivals(o: &mut Outcome, probes: &[Probe], others: &[(String, Vec<Series>)], depth: f64) {
    let mut t = Table::new(
        &format!("Llegada de {} cm de agua (min)", num(depth * 100.0, 0)),
        &["Punto", "HYDROSIM", "Otros"],
    );
    let mut bad = Vec::new();
    for (k, p) in probes.iter().enumerate() {
        let v: Vec<f64> = others
            .iter()
            .filter_map(|(_, s)| s[k].first_above(depth))
            .collect();
        let Some(own) = p.depth.first_above(depth) else {
            if v.len() * 2 > others.len() {
                bad.push((k + 1).to_string());
            }
            continue;
        };
        if v.is_empty() {
            continue;
        }
        let (lo, hi) = range(&v);
        // 5 % o un intervalo de los datos ajenos, lo que sea mayor.
        let slack = |x: f64| (0.05 * x).max(OTHERS_STEP);
        if own < lo - slack(lo) || own > hi + slack(hi) {
            bad.push((k + 1).to_string());
        }
        t.rows.push(vec![
            (k + 1).to_string(),
            num(own / 60.0, 1),
            if v.len() == 1 {
                num(lo / 60.0, 1)
            } else {
                format!("{} a {}", num(lo / 60.0, 1), num(hi / 60.0, 1))
            },
        ]);
    }
    let n = t.rows.len();
    o.check(
        "Tiempo de llegada dentro del rango (± 5 % o 6 min)",
        if bad.is_empty() {
            format!("{n} de {n} puntos")
        } else {
            format!("fuera: {}", bad.join(", "))
        },
        "todos los puntos".into(),
        bad.is_empty(),
    );
    o.tables.push(t);
}

/// Intervalo de los resultados publicados de los otros motores (s).
const OTHERS_STEP: f64 = 360.0;

fn chart(o: &mut Outcome, title: &str, probes: &[Probe], engines: &Engines, pick: &[usize]) {
    let panels = pick
        .iter()
        .map(|k| Panel {
            title: format!("Punto {k}"),
            model: probes[k - 1].level.clone(),
            others: engines
                .iter()
                .filter(|(e, _)| *e != SIMPLIFIED)
                .map(|(_, s)| s[k - 1].clone())
                .collect(),
            measured: None,
        })
        .collect();
    let svg = render(&Chart {
        title,
        y: "nivel (m)",
        x: ("horas", 3600.0),
        panels,
    });
    o.charts.push((o.id.into(), svg));
}

const GROUP: &str = "Grupo de comparación: HEC-RAS 7.0.1 (dos formulaciones), TELEMAC-2D 9.1.1,
    ANUGA 4.0.1 y LISFLOOD-FP 8.3 (FV1 y DG2).";

pub fn test1() -> Result<Outcome> {
    let mut o = Outcome::new(
        "ea1",
        "EA 1 · Llenado de una zona desconectada",
        Kind::Engines,
        &format!(
            "Canal de 700 m con una hondonada detrás de un umbral a 10,25 m. El nivel sube, la
             llena y baja: el agua debe quedar retenida a la cota del umbral. Celdas de 10 m,
             20 h. {GROUP}"
        ),
    );
    let c = setup1()?;
    let mut s = c.solver(10.0, c.manning, Params::default())?;
    let p = c.probes(&mut s, 60.0)?;
    let e = data::engines(&file("ea1", "engines.json"), "wl")?;
    against_engines(&mut o, &p, &e);
    let end = p[1].level.last().unwrap_or(f64::NAN);
    o.at_most(
        "Diferencia entre el nivel final retenido y el umbral",
        (end - 10.25).abs() * 100.0,
        1.0,
        2,
        "cm",
    );
    chart(
        &mut o,
        "EA 1 · Nivel en los puntos de control",
        &p,
        &e,
        &[1, 2],
    );
    o.mass.push(mass_error(&s));
    Ok(o)
}

pub fn test2() -> Result<Outcome> {
    let mut o = Outcome::new(
        "ea2",
        "EA 2 · Llenado de hondonadas",
        Kind::Engines,
        &format!(
            "Llanura de 2 × 2 km con 16 hondonadas de medio metro. Entran 97 200 m³ por una
             esquina y se reparten durante 48 h. Celdas de 20 m. {GROUP}"
        ),
    );
    let c = setup2()?;
    let mut s = c.solver(20.0, c.manning, Params::default())?;
    let p = c.probes(&mut s, 300.0)?;
    let e = data::engines(&file("ea2", "engines.json"), "wl")?;
    against_engines(&mut o, &p, &e);
    let wet: Vec<usize> = (1..=p.len())
        .filter(|k| p[k - 1].level.max().is_some())
        .collect();
    chart(
        &mut o,
        "EA 2 · Nivel en los puntos que se mojan",
        &p,
        &e,
        &wet,
    );
    o.mass.push(mass_error(&s));
    Ok(o)
}

/// Resultados de ANUGA cada 20 s para el caso 4: tirante y velocidad por punto.
fn anuga4() -> Result<Vec<[Series; 2]>> {
    let (header, rows) = data::table(&file("ea4", "anuga_1min.csv"))?;
    let column = |name: String| -> Result<Series> {
        let k = header
            .iter()
            .position(|h| *h == name)
            .context("falta una columna de ANUGA")?;
        let mut s = Series::default();
        for r in &rows {
            s.push(r[0], Some(r[k]));
        }
        Ok(s)
    };
    (1..=6)
        .map(|k| Ok([column(format!("depth_{k}"))?, column(format!("speed_{k}"))?]))
        .collect()
}

pub fn test4() -> Result<Outcome> {
    let mut o = Outcome::new(
        "ea4",
        "EA 4 · Avance sobre una llanura",
        Kind::Engines,
        &format!(
            "Rotura de una defensa: hasta 20 m³/s entran por 20 m de borde a una llanura seca y
             plana de 1 × 2 km. Mide la velocidad del frente. Celdas de 5 m, 5 h. {GROUP} Los
             tiempos de llegada y las velocidades se comparan sólo con ANUGA, único con
             resultados cada 20 s."
        ),
    );
    let c = setup4()?;
    let mut s = c.solver(5.0, c.manning, Params::default())?;
    let p = c.probes(&mut s, 20.0)?;
    let e = data::engines(&file("ea4", "engines.json"), "wl")?;
    against_engines(&mut o, &p, &e);
    let a = anuga4()?;
    let depth: Vec<Series> = a.iter().map(|s| s[0].clone()).collect();
    arrivals(&mut o, &p, &[("anuga".into(), depth)], 0.05);
    let mut t = Table::new("Velocidad máxima (m/s)", &["Punto", "HYDROSIM", "ANUGA"]);
    for (k, (p, a)) in p.iter().zip(&a).enumerate() {
        t.rows.push(vec![
            (k + 1).to_string(),
            num(p.speed.max().unwrap_or(f64::NAN), 2),
            num(a[1].max().unwrap_or(f64::NAN), 2),
        ]);
    }
    o.tables.push(t);
    let panels = (0..6)
        .map(|k| Panel {
            title: format!("Punto {}", k + 1),
            model: p[k].depth.clone(),
            others: e
                .iter()
                .filter(|(e, _)| *e != SIMPLIFIED)
                .map(|(_, s)| s[k].clone())
                .collect(),
            measured: None,
        })
        .collect();
    let svg = render(&Chart {
        title: "EA 4 · Tirante en los puntos de control",
        y: "tirante (m)",
        x: ("horas", 3600.0),
        panels,
    });
    o.charts.push(("ea4".into(), svg));
    o.mass.push(mass_error(&s));
    Ok(o)
}

pub fn test5() -> Result<Outcome> {
    let mut o = Outcome::new(
        "ea5",
        "EA 5 · Rotura de una presa en un valle",
        Kind::Engines,
        &format!(
            "3 000 m³/s bajan por un valle real de 17 km, con tramos rápidos y lentos. Celdas de
             50 m, 30 h. {GROUP}"
        ),
    );
    let c = setup5()?;
    let mut s = c.solver(50.0, c.manning, Params::default())?;
    let p = c.probes(&mut s, 60.0)?;
    let e = data::engines(&file("ea5", "engines.json"), "wl")?;
    against_engines(&mut o, &p, &e);
    let others: Vec<(String, Vec<Series>)> = data::engines(&file("ea5", "engines.json"), "h")?
        .into_iter()
        .filter(|(e, _)| e != SIMPLIFIED)
        .collect();
    arrivals(&mut o, &p, &others, 0.05);
    let mut t = Table::new(
        "Velocidad máxima de HYDROSIM (m/s)",
        &["Punto", "Velocidad"],
    );
    for (k, p) in p.iter().enumerate() {
        t.rows.push(vec![
            (k + 1).to_string(),
            num(p.speed.max().unwrap_or(f64::NAN), 2),
        ]);
    }
    o.tables.push(t);
    let all: Vec<usize> = (1..=p.len()).collect();
    chart(
        &mut o,
        "EA 5 · Nivel en los puntos de control",
        &p,
        &e,
        &all,
    );
    o.mass.push(mass_error(&s));
    Ok(o)
}

/// La ecuación inercial local contra LISFLOOD-FP, que la usa igual, y contra
/// las ecuaciones completas del propio HYDROSIM.
pub fn local_inertial() -> Result<Outcome> {
    let mut o = Outcome::new(
        "inercial",
        "Ecuación inercial local",
        Kind::Engines,
        "La opción aproximada en los casos EA 2 y EA 4 (flujo lento) y EA 5 (con tramos rápidos).
         Debe dar lo mismo que LISFLOOD-FP 8.3 con esa ecuación, y parecerse a las completas donde
         el flujo es lento.",
    );
    let mut t = Table::new(
        "Mayor diferencia de nivel máximo entre los puntos (m)",
        &[
            "Caso",
            "Con LISFLOOD-FP inercial",
            "Con las ecuaciones completas",
            "Área con Froude mayor que 0,5",
            "Tiempo de cálculo frente a las completas",
        ],
    );
    let cases = [
        ("ea2", setup2()?, 20.0, 172_800.0, true),
        ("ea4", setup4()?, 5.0, 18_000.0, true),
        ("ea5", setup5()?, 50.0, 108_000.0, false),
    ];
    for (id, mut c, dx, t_end, slow) in cases {
        c.t_end = t_end;
        let mut timed = |equations| -> Result<(Solver, Vec<Probe>, f64)> {
            let p = Params {
                equations,
                ..Params::default()
            };
            let clock = std::time::Instant::now();
            let mut s = c.solver(dx, c.manning, p)?;
            let probes = c.probes(&mut s, 60.0)?;
            o.mass.push(mass_error(&s));
            Ok((s, probes, clock.elapsed().as_secs_f64()))
        };
        let (_, full, full_s) = timed(Equations::Full)?;
        let (s, own, own_s) = timed(Equations::LocalInertial)?;
        let engines = data::engines(&file(id, "engines.json"), "wl")?;
        let theirs = &engines[SIMPLIFIED];
        let (mut bad, mut n) = (Vec::new(), 0);
        let mut worst = [0.0f64; 2];
        for (k, p) in own.iter().enumerate() {
            if p.level.max().is_none() && theirs[k].max().is_none() {
                continue;
            }
            n += 1;
            // Seco: cuenta como agua a la cota del terreno.
            let [a, b, f] =
                [&p.level, &theirs[k], &full[k].level].map(|s| s.max().unwrap_or(p.bed));
            let slack = (0.05 * (b - p.bed)).max(0.02);
            if (a - b).abs() > slack || (slow && (a - f).abs() > slack) {
                bad.push((k + 1).to_string());
            }
            worst = [worst[0].max((a - b).abs()), worst[1].max((a - f).abs())];
        }
        o.check(
            &if slow {
                format!(
                    "{}: nivel máximo como LISFLOOD-FP y las completas",
                    id.to_uppercase()
                )
            } else {
                format!("{}: nivel máximo como LISFLOOD-FP", id.to_uppercase())
            },
            if bad.is_empty() {
                format!("{n} de {n} puntos")
            } else {
                format!("fuera: {}", bad.join(", "))
            },
            "± 2 cm o 5 % del tirante".into(),
            bad.is_empty() && n > 0,
        );
        let x = s.extremes();
        let wet = x.depth.iter().filter(|h| **h >= hs_surface::FROUDE_DEPTH);
        let fast = x.froude.iter().filter(|f| **f > 0.5).count();
        t.rows.push(vec![
            id.to_uppercase(),
            num(worst[0], 3),
            num(worst[1], 3),
            format!(
                "{} %",
                num(100.0 * fast as f64 / wet.count().max(1) as f64, 0)
            ),
            format!("1/{}", num(full_s / own_s, 1)),
        ]);
    }
    o.tables.push(t);
    Ok(o)
}
