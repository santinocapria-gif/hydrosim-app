//! Superficie y red juntas. Los tres casos tienen un estado final exacto que no
//! depende de los coeficientes de la boca; sus definiciones y los resultados de
//! los otros motores son de *Benchmark1d2d* (casos A12-010 a A12-012).

use crate::model::{impervious, mass_error, place};
use crate::series::Series;
use crate::svg::{Chart, Panel, render};
use crate::{Kind, Outcome, data, num};
use anyhow::{Context, Result};
use hs_coupling::{Coupled, Settings, layout, stable_step};
use hs_mesh::{Grid, Side};
use hs_model::network::*;
use hs_surface::{Boundary, Params, Solver, TimeSeries};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// SWMM admite una sola simulación por proceso.
static SERIAL: Mutex<()> = Mutex::new(());

/// Área de una cámara de 1,2 m de diámetro (m²).
const CHAMBER: f64 = 1.13;
/// Boca de 60 cm: el perímetro y el área que fijan los tres casos.
const MOUTH: Cover = Cover::Open { diameter: 0.6 };

struct Net(Network);

impl Net {
    fn new() -> Self {
        Self(Network::new("Red", String::new(), String::new()))
    }

    fn node(&mut self, name: &str, position: [f64; 2], invert: f64, kind: NodeKind) -> u32 {
        let id = self.0.new_id();
        self.0.nodes.push(Node {
            id,
            name: name.into(),
            position,
            invert,
            initial_depth: 0.0,
            inflow: None,
            kind,
        });
        id
    }

    fn chamber(&mut self, name: &str, p: [f64; 2], invert: f64, rim: f64, cover: Cover) -> u32 {
        let area = CHAMBER;
        self.node(name, p, invert, NodeKind::Chamber { rim, area, cover })
    }

    fn outfall(&mut self, name: &str, invert: f64, tailwater: Tailwater, flap: bool) -> u32 {
        let kind = NodeKind::Outfall { tailwater, flap };
        self.node(name, [1000.0, 0.0], invert, kind)
    }

    fn pipe(&mut self, name: &str, from: u32, to: u32, length: f64, diameter: f64) {
        let id = self.0.new_id();
        self.0.links.push(Link {
            id,
            name: name.into(),
            from,
            to,
            kind: LinkKind::Conduit(Conduit {
                length,
                section: Section::Circular { diameter },
                ..Default::default()
            }),
        });
    }

    fn inflow(&mut self, node: u32, q: TimeSeries) {
        if let Some(n) = self.0.nodes.iter_mut().find(|n| n.id == node) {
            n.inflow = Some(q);
        }
    }
}

/// Lo registrado cada `every` segundos.
struct Record {
    /// Volumen sobre la superficie (m³).
    surface: Series,
    /// Caudal de la red a la superficie (m³/s).
    exchange: Series,
    /// Tirante en las celdas pedidas (m).
    depths: Vec<Series>,
    balance: hs_coupling::Balance,
    mass: f64,
}

fn simulate(
    g: &Grid,
    boundaries: Vec<Boundary>,
    depth: impl Fn(usize) -> f64,
    n: &Network,
    points: &[[f64; 2]],
    t_end: f64,
    every: f64,
) -> Result<Record> {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir()?;
    let mut s = Solver::new(g, Params::default(), boundaries, vec![impervious()], None)?;
    place(&mut s);
    s.set_state(|c| [depth(c), 0.0, 0.0]);
    let settings = Settings {
        duration_s: t_end,
        step_s: stable_step(n),
        report_s: 60.0,
    };
    let mut k = Coupled::new(s, n, &layout(n, g)?, dir.path(), settings)?;
    let cells: Vec<usize> = points
        .iter()
        .map(|p| g.cell_near(*p, 0.0).context("punto fuera de la malla"))
        .collect::<Result<_>>()?;
    let mut r = Record {
        surface: Series::default(),
        exchange: Series::default(),
        depths: vec![Series::default(); cells.len()],
        balance: k.balance(),
        mass: 0.0,
    };
    r.surface.push(0.0, Some(k.surface.storage()));
    for j in 1..=(t_end / every).round() as usize {
        let t = j as f64 * every;
        k.run_until(t, |_| {})?;
        r.surface.push(t, Some(k.surface.storage()));
        r.exchange.push(t, Some(-k.connection_flow(0)));
        for (c, d) in cells.iter().zip(&mut r.depths) {
            d.push(t, Some(k.surface.depth(*c)));
        }
    }
    r.balance = k.balance();
    r.mass = mass_error(&k.surface);
    k.finish()?;
    Ok(r)
}

/// Volumen en superficie de los otros acoplamientos (m³).
fn others(case: &str) -> Result<Vec<Series>> {
    type Raw = BTreeMap<String, BTreeMap<String, Vec<f64>>>;
    let path = data::data("coupled").join(format!("{case}.json"));
    let raw: Raw = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    raw.into_values()
        .map(|mut e| {
            let t = e.remove("t").context("falta t")?;
            let v = e.remove("surface").context("falta surface")?;
            Ok(Series {
                t,
                v: v.into_iter().map(Some).collect(),
            })
        })
        .collect()
}

fn finish(o: &mut Outcome, case: &str, r: Record) -> Result<()> {
    o.at_most(
        "Error de volumen del conjunto",
        r.balance.relative_error.abs() * 100.0,
        1.0,
        3,
        "%",
    );
    o.mass.push(r.mass);
    let svg = render(&Chart {
        title: &format!("{} · Agua en superficie", o.title.clone()),
        y: "volumen (m³)",
        x: ("minutos", 60.0),
        panels: vec![Panel {
            title: "Volumen sobre el terreno".into(),
            model: r.surface,
            others: others(case)?,
            measured: None,
        }],
    });
    o.charts.push((o.id.into(), svg));
    Ok(())
}

const OTHERS: &str = "El gráfico muestra además SWMM acoplado con ANUGA y OpenSWMM 2D.";

pub fn surcharge_onto_street() -> Result<Outcome> {
    let mut o = Outcome::new(
        "camara-calle",
        "Cámara que rebalsa sobre una calle",
        Kind::Exact,
        &format!(
            "0,5 m³/s llegan a una cámara sin salida y suben a una calle de 10 m de ancho al
             0,5 %. En régimen, la calle lleva todo el caudal con el tirante normal de Manning,
             77,7 mm. {OTHERS}"
        ),
    );
    let (slope, manning, q) = (0.005, 0.02, 0.05);
    let mut g = Grid::rectangular(200, 10, 1.0, manning, |x, _| 1.0 - slope * x);
    g.set_side(Side::East, 0);
    let mut n = Net::new();
    let j0 = n.chamber("J0", [1000.0, 10.0], -1.0, 9.0, Cover::Sealed);
    let m1 = n.chamber("M1", [25.0, 5.0], -1.125, 0.875, MOUTH);
    let cap = n.outfall("CAP", -1.125, Tailwater::Fixed(50.0), true);
    n.pipe("P1", j0, m1, 50.0, 0.6);
    n.pipe("STUB", m1, cap, 1.0, 0.1);
    n.inflow(j0, TimeSeries::constant(0.5));
    let out = vec![Boundary::NormalDepth { slope }];
    let sections: Vec<[f64; 2]> = [100.5, 150.5]
        .iter()
        .flat_map(|x| (0..10).map(move |j| [*x, j as f64 + 0.5]))
        .collect();
    let r = simulate(&g, out, |_| 0.0, &n.0, &sections, 1800.0, 30.0)?;
    let exact = (manning * q / f64::sqrt(slope)).powf(0.6);
    let flow = r.exchange.last().unwrap_or(f64::NAN);
    o.at_most(
        "Error del caudal que sube a la calle",
        (flow / 0.5 - 1.0).abs() * 100.0,
        1.0,
        3,
        "%",
    );
    for (k, x) in [75, 125].iter().enumerate() {
        let d = &r.depths[k * 10..(k + 1) * 10];
        let mean = d.iter().filter_map(Series::last).sum::<f64>() / 10.0;
        o.at_most(
            &format!("Error del tirante a {x} m de la cámara"),
            (mean / exact - 1.0).abs() * 100.0,
            1.0,
            3,
            "%",
        );
    }
    finish(&mut o, "A12-010", r)?;
    Ok(o)
}

pub fn yard_into_pipe() -> Result<Outcome> {
    let mut o = Outcome::new(
        "patio-conducto",
        "Patio inundado que desagota por un conducto",
        Kind::Exact,
        &format!(
            "Un patio de 30 × 30 m con 30 cm de agua desagota por una boca elevada 5 cm y un
             conducto de 30 cm. Deben salir 225 m³ y quedar los 5 cm bajo la boca. {OTHERS}"
        ),
    );
    let mut g = Grid::rectangular(30, 30, 1.0, 0.02, |_, _| 0.0);
    let center = [15.5, 15.5];
    let c = g.cell_near(center, 0.0).context("centro del patio")?;
    g.z[c] = 0.05;
    let mut n = Net::new();
    let m1 = n.chamber("M1", center, -2.0, 0.05, MOUTH);
    let o1 = n.outfall("O1", -3.0, Tailwater::Free, false);
    n.pipe("P1", m1, o1, 100.0, 0.3);
    let z = g.z.clone();
    let r = simulate(
        &g,
        vec![],
        |c| 0.3 - z[c],
        &n.0,
        &[[5.5, 5.5]],
        7200.0,
        60.0,
    )?;
    let level = r.depths[0].last().unwrap_or(f64::NAN);
    o.at_most(
        "Nivel final sobre la boca (tiende a 0)",
        (level - 0.05) * 1e3,
        10.0,
        1,
        "mm",
    );
    let left = r.balance.network_outflow + r.balance.network_storage;
    let expected = 225.0 - 900.0 * (level - 0.05);
    o.at_most(
        "Diferencia entre lo que salió y lo que falta en el patio",
        (left / expected - 1.0).abs() * 100.0,
        1.0,
        3,
        "%",
    );
    o.note(
        "HYDROSIM ubica la boca a la cota del terreno de su celda: para elevarla 5 cm se
         levantó esa celda (1 m²).",
    );
    o.note(&format!(
        "Salieron {} m³ en dos horas; el vaciado sigue, cada vez más lento.",
        num(r.balance.network_outflow, 1)
    ));
    finish(&mut o, "A12-011", r)?;
    Ok(o)
}

pub fn surcharge_and_return() -> Result<Outcome> {
    let mut o = Outcome::new(
        "ida-vuelta",
        "Rebalse y retorno por la misma cámara",
        Kind::Exact,
        &format!(
            "180 m³ llegan en 20 min a una cámara cuyo conducto de salida no alcanza. El agua
             sube a una hondonada y vuelve a bajar por la misma boca. A las 3 h debe haber salido
             todo. {OTHERS}"
        ),
    );
    let g = Grid::rectangular(20, 20, 1.0, 0.02, |x, y| 0.01 * (x - 10.0).hypot(y - 10.0));
    let mut n = Net::new();
    let j0 = n.chamber("J0", [1000.0, 10.0], -2.0, 8.0, Cover::Sealed);
    let m1 = n.chamber("M1", [10.0, 10.0], -2.2, 0.0, MOUTH);
    let o1 = n.outfall("O1", -3.2, Tailwater::Free, false);
    n.pipe("P1", j0, m1, 50.0, 0.5);
    n.pipe("P2", m1, o1, 100.0, 0.25);
    n.inflow(
        j0,
        TimeSeries::new(vec![(0.0, 0.0), (600.0, 0.3), (1200.0, 0.0)])?,
    );
    let r = simulate(&g, vec![], |_| 0.0, &n.0, &[], 10_800.0, 60.0)?;
    o.at_most(
        "Diferencia entre lo que entró (180 m³) y lo que salió",
        (r.balance.network_outflow / 180.0 - 1.0).abs() * 100.0,
        1.0,
        3,
        "%",
    );
    o.at_most(
        "Agua que queda en superficie",
        r.balance.surface_storage,
        0.1,
        3,
        "m³",
    );
    finish(&mut o, "A12-012", r)?;
    Ok(o)
}
