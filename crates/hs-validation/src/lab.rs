//! Ensayos de laboratorio.

use crate::model::{mass_error, run, solver};
use crate::series::{Series, rmse};
use crate::svg::{Chart, Panel, render};
use crate::{Kind, Outcome, Table, data, num};
use anyhow::{Context, Result};
use hs_coupling::Opening;
use hs_mesh::{MeshInput, build};
use hs_model::vector::Geometry;
use hs_surface::{Boundary, Params, TimeSeries};

/// Captación por una boca circular (Rubinato et al., 2017, tabla 2).
pub fn rubinato() -> Result<Outcome> {
    let mut o = Outcome::new(
        "rubinato",
        "Captación por una boca de cámara (Rubinato)",
        Kind::Laboratory,
        "Agua en lámina de 8 a 11 mm que cae a una cámara de 24 cm de diámetro, con el conducto
         sin llenar. Se compara el caudal medido con la ley que usa HYDROSIM (vertedero de
         HEC-22) para el tirante medido.",
    );
    let (header, rows) = data::table(&data::data("rubinato").join("steady_exchange.csv"))?;
    let column = |name: &str| {
        header
            .iter()
            .position(|h| h == name)
            .with_context(|| format!("falta {name}"))
    };
    let (q, h) = (column("q_e_lps")?, column("h_s_m")?);
    let text = std::fs::read_to_string(data::data("rubinato").join("steady_exchange.csv"))?;
    let mouth = Opening::round(0.24, true);
    let mut t = Table::new(
        "Caudal captado",
        &[
            "Tirante (mm)",
            "Medido (l/s)",
            "HYDROSIM (l/s)",
            "Diferencia",
        ],
    );
    let mut e = Vec::new();
    for (r, _) in rows
        .iter()
        .zip(text.lines().skip(1))
        .filter(|(_, l)| l.starts_with("S1,"))
    {
        let model = mouth.free_flow(r[h]) * 1e3;
        let diff = model / r[q] - 1.0;
        e.push(diff);
        t.rows.push(vec![
            num(r[h] * 1e3, 1),
            num(r[q], 2),
            num(model, 2),
            format!(
                "{}{} %",
                if diff > 0.0 { "+" } else { "" },
                num(diff * 100.0, 0)
            ),
        ]);
    }
    let mean = e.iter().sum::<f64>() / e.len() as f64;
    o.at_most("Diferencia media", mean.abs() * 100.0, 25.0, 1, "%");
    o.tables.push(t);
    o.note(
        "El mismo ensayo trae 21 mediciones con el conducto en carga. No se comparan: ahí manda
         la pérdida de carga del chorro dentro de la cámara, que ni SWMM ni HYDROSIM
         representan. En carga, el caudal por una cámara chica con mucho flujo pasante puede
         diferir varias veces.",
    );
    Ok(o)
}

/// Tsunami sobre un modelo de Monai a escala 1:400 (Okushiri, 1993).
pub fn monai() -> Result<Outcome> {
    let mut o = Outcome::new(
        "monai",
        "Ola sobre la costa de Monai",
        Kind::Laboratory,
        "Modelo físico 1:400 del valle de Monai (CRIEPI, Japón): una ola entra por un borde y
         trepa por la costa. Se comparan los niveles medidos en tres sensores. Celdas de
         1,4 cm, 25 s.",
    );
    let file = |n: &str| data::external("monai").join(n);
    let mut dem = data::raster(&file("Benchmark_2_Bathymetry.asc"))?;
    // El archivo trae profundidades positivas hacia arriba, en metros.
    dem.crs = Some(hs_gis::Crs::from_epsg(27700)?);
    let (_, wave) = data::table(&file("Benchmark_2_input.txt"))?;
    let wave: Vec<(f64, f64)> = wave.iter().map(|r| (r[0], r[1])).collect();
    let last = wave.last().context("onda vacía")?.0;
    let side = Geometry::LineString(vec![[-0.013, 0.0, 0.0], [-0.013, 3.402, 0.0]]);
    let (g, _) = build(&MeshInput {
        dem: &dem,
        cell_size: 0.014,
        domain: None,
        buildings: vec![],
        crests: vec![],
        manning: vec![0.0025],
        default_material: 0,
        zones: vec![],
        boundaries: vec![&side],
        perimeter: false,
        coarsen: None,
    })?;
    let mut s = solver(
        &g,
        Params::default(),
        vec![Boundary::Stage(TimeSeries::new(wave)?)],
    )?;
    s.set_state(|c| [(-g.z[c]).max(0.0), 0.0, 0.0]);
    let gauges = [[4.521, 1.196], [4.521, 1.696], [4.521, 2.196]];
    let t_end = last.min(22.5);
    let p: Vec<_> = run(&mut s, &gauges, t_end, 0.05)
        .into_iter()
        .collect::<Option<_>>()
        .context("sensor fuera de la malla")?;
    let (_, rows) = data::table(&file("output_ch5-7-9.txt"))?;
    let mut t = Table::new(
        "Sensores (cm)",
        &[
            "Sensor",
            "Máximo medido",
            "Máximo HYDROSIM",
            "Error medio cuadrático",
            "Atraso del máximo (s)",
        ],
    );
    let mut panels = Vec::new();
    for (k, name) in ["5", "7", "9"].iter().enumerate() {
        let mut m = Series::default();
        for r in rows.iter().filter(|r| r[0] <= t_end) {
            m.push(r[0], Some(r[k + 1] / 100.0));
        }
        let level = &p[k].level;
        let (peak, high) = (
            level.max().context("sensor seco")?,
            m.max().context("sin mediciones")?,
        );
        let when = |s: &Series, v: f64| s.first_above(v).unwrap_or(f64::NAN);
        let delay = when(level, peak) - when(&m, high);
        let e = rmse(level, &m).context("sin instantes comunes")?;
        o.at_most(
            &format!("Sensor {name}: error medio cuadrático sobre el máximo medido"),
            e / high * 100.0,
            20.0,
            1,
            "%",
        );
        o.at_most(
            &format!("Sensor {name}: error del máximo"),
            (peak / high - 1.0).abs() * 100.0,
            20.0,
            1,
            "%",
        );
        t.rows.push(vec![
            name.to_string(),
            num(high * 100.0, 2),
            num(peak * 100.0, 2),
            num(e * 100.0, 2),
            num(delay, 2),
        ]);
        panels.push(Panel {
            title: format!("Sensor {name}"),
            model: level.clone(),
            others: vec![],
            measured: Some(m),
        });
    }
    o.tables.push(t);
    let svg = render(&Chart {
        title: "Monai · Nivel en los sensores",
        y: "nivel (m)",
        x: ("segundos", 1.0),
        panels,
    });
    o.charts.push(("monai".into(), svg));
    o.mass.push(mass_error(&s));
    Ok(o)
}
