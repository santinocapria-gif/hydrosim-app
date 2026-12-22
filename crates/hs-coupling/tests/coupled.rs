//! Superficie y red juntas: leyes de vaciado, equilibrio y conservación.
//! En serie porque SWMM admite una sola simulación por proceso.

use hs_coupling::*;
use hs_mesh::{Grid, Side};
use hs_model::hydrology::InfiltrationModel;
use hs_model::network::*;
use hs_model::surface::TimeSeries;
use hs_surface::{Boundary, G, Params, Solver, SurfaceMaterial};
use std::sync::{Mutex, MutexGuard};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn surface(g: &Grid, boundaries: Vec<Boundary>, depth: impl Fn(usize) -> f64) -> Solver {
    let m = SurfaceMaterial {
        infiltration: InfiltrationModel::Impervious,
        depression_m: 0.0,
    };
    let mut s = Solver::new(g, Params::default(), boundaries, vec![m], None).unwrap();
    s.set_state(|c| [depth(c), 0.0, 0.0]);
    s
}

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
        let kind = NodeKind::Chamber {
            rim,
            area: 1.13,
            cover,
        };
        self.node(name, p, invert, kind)
    }

    fn outfall(&mut self, name: &str, p: [f64; 2], invert: f64, tailwater: Tailwater) -> u32 {
        let kind = NodeKind::Outfall {
            tailwater,
            flap: false,
        };
        self.node(name, p, invert, kind)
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

    fn inlet(&mut self, name: &str, position: [f64; 2], node: u32, kind: InletKind) {
        let id = self.0.new_id();
        self.0.inlets.push(Inlet {
            id,
            name: name.into(),
            position,
            node,
            kind,
            clogging: 0.0,
        });
    }
}

fn couple(s: Solver, g: &Grid, n: &Network, duration_s: f64) -> (Coupled, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    let l = layout(n, g).unwrap();
    let settings = Settings {
        duration_s,
        step_s: stable_step(n),
        report_s: 60.0,
    };
    (Coupled::new(s, n, &l, d.path(), settings).unwrap(), d)
}

/// Cubeta plana de 10 × 10 m con una red que nunca se llena: la boca descarga
/// libre y el nivel sigue la solución exacta de cada ley.
fn emptying(h0: f64, kind: Option<InletKind>, times: &[f64]) -> Vec<f64> {
    let g = Grid::rectangular(10, 10, 1.0, 0.0, |_, _| 10.0);
    let mut n = Net::new();
    let center = [5.5, 5.5];
    let cover = match kind {
        None => Cover::Open { diameter: 0.3 },
        Some(_) => Cover::Sealed,
    };
    let c = n.chamber("C", center, 5.0, 10.0, cover);
    if let Some(k) = kind {
        n.inlet("S", center, c, k);
    }
    let o = n.outfall("O", [50.0, 5.0], 3.0, Tailwater::Free);
    n.pipe("T", c, o, 40.0, 1.2);
    let s = surface(&g, vec![], |_| h0);
    let (mut k, _d) = couple(s, &g, &n.0, *times.last().unwrap());
    let out = times
        .iter()
        .map(|t| {
            k.run_until(*t, |_| {}).unwrap();
            k.surface.storage() / 100.0
        })
        .collect();
    let b = k.balance();
    assert!((b.captured - (100.0 * h0 - b.surface_storage)).abs() < 1e-9);
    out
}

#[test]
fn empties_like_an_orifice() {
    let _g = serial();
    let h0: f64 = 0.6;
    // √h = √h₀ − C·A·√(2g)·t / (2·S)
    let k = ORIFICE * std::f64::consts::PI * 0.0225 * (2.0 * G).sqrt() / 200.0;
    let t = [60.0, 120.0, 200.0];
    for (t, h) in t.iter().zip(emptying(h0, None, &t)) {
        let exact = (h0.sqrt() - k * t).powi(2);
        assert!(exact > 0.14, "fuera del rango de orificio");
        assert!((h / exact - 1.0).abs() < 0.01, "{t}: {h} vs {exact}");
    }
}

#[test]
fn empties_like_a_weir() {
    let _g = serial();
    let h0: f64 = 0.04;
    let kind = InletKind::Grate {
        length: 0.1,
        width: 0.1,
        open_fraction: 1.0,
        curb: false,
    };
    // 1/√h = 1/√h₀ + C·P·t / (2·S)
    let k = WEIR * 0.4 / 200.0;
    let t = [60.0, 300.0, 900.0];
    for (t, h) in t.iter().zip(emptying(h0, Some(kind), &t)) {
        let exact = (1.0 / h0.sqrt() + k * t).powi(-2);
        assert!((h / exact - 1.0).abs() < 0.03, "{t}: {h} vs {exact}");
    }
}

/// Dos cubetas separadas por una pared y unidas por un conducto: terminan al
/// mismo nivel, sin perder agua y sin que el intercambio oscile.
#[test]
fn communicating_basins_reach_the_same_level() {
    let _g = serial();
    let mut g = Grid::rectangular(21, 10, 1.0, 0.02, |_, _| 10.0);
    for j in 0..10 {
        g.active[j * 21 + 10] = false;
    }
    let mut n = Net::new();
    let open = Cover::Open { diameter: 0.8 };
    let a = n.chamber("A", [5.5, 5.5], 8.5, 10.0, open);
    let b = n.chamber("B", [15.5, 5.5], 8.5, 10.0, open);
    n.pipe("T", a, b, 40.0, 0.5);
    // Red aparte y seca: el motor exige una descarga.
    let x = n.chamber("X", [90.0, 0.0], 5.0, 8.0, Cover::Sealed);
    let o = n.outfall("O", [99.0, 0.0], 4.0, Tailwater::Free);
    n.pipe("U", x, o, 10.0, 0.3);
    let s = surface(&g, vec![], |c| if c % 21 < 10 { 0.8 } else { 0.0 });
    let (mut k, _d) = couple(s, &g, &n.0, 3600.0);
    let start = k.surface.storage();
    k.run_until(2400.0, |_| {}).unwrap();
    let mean = |k: &Coupled, east: bool| {
        (0..210)
            .filter(|c| g.active[*c] && (c % 21 > 10) == east)
            .map(|c| k.surface.depth(c))
            .sum::<f64>()
            / 100.0
    };
    let (w, e) = (mean(&k, false), mean(&k, true));
    assert!((w - e).abs() < 2e-3 && w > 0.3, "{w} {e}");
    // Régimen: lo que pasa por las bocas es despreciable.
    let mut worst = 0.0f64;
    k.run_until(3600.0, |k| worst = worst.max(k.connection_flow(0).abs()))
        .unwrap();
    assert!(worst < 2e-3, "el intercambio oscila: {worst} m³/s");
    let b = k.balance();
    // Llenado brusco de un conducto seco: ver `STEP_FACTOR`.
    assert!((b.error / start).abs() < 1e-2, "{b:?}");
    let (s, _) = k.finish().unwrap();
    assert!(s.ledger().relative_error(s.storage()).abs() < 1e-12);
}

/// El conducto se tapa y todo el caudal de la cámara sale por la tapa.
#[test]
fn a_blocked_pipe_sends_the_flow_to_the_surface() {
    let _g = serial();
    let mut g = Grid::rectangular(20, 20, 1.0, 0.03, |_, _| 10.0);
    g.set_side(Side::East, 0);
    let mut n = Net::new();
    let a = n.chamber("A", [5.5, 5.5], 8.0, 10.0, Cover::Lid { diameter: 0.6 });
    let o = n.outfall("O", [90.0, 5.5], 7.5, Tailwater::Free);
    n.pipe("T", a, o, 50.0, 0.5);
    let LinkKind::Conduit(c) = &mut n.0.links[0].kind else {
        unreachable!()
    };
    c.closed_from = Some(0.0);
    n.0.nodes[0].inflow = Some(TimeSeries::constant(0.05));
    let s = surface(&g, vec![Boundary::FreeFall], |_| 0.0);
    let (mut k, _d) = couple(s, &g, &n.0, 1800.0);
    k.run_until(1500.0, |_| {}).unwrap();
    let mut flow = (f64::MAX, f64::MIN);
    k.run_until(1800.0, |k| {
        let q = -k.connection_flow(0);
        flow = (flow.0.min(q), flow.1.max(q));
    })
    .unwrap();
    assert!(
        (flow.0 - 0.05).abs() < 5e-4 && (flow.1 - 0.05).abs() < 5e-4,
        "{flow:?}"
    );
    let b = k.balance();
    // Queda lleno el pozo; el resto salió.
    assert!(
        (b.surcharged - (b.network_inflow - b.network_storage)).abs() < 0.01 * b.network_inflow,
        "{b:?}"
    );
    assert!(b.surface_outflow > 60.0 && b.network_outflow == 0.0);
    // Caso exigente para SWMM: conducto lleno en una punta y seco en la otra.
    assert!(b.relative_error.abs() < 1e-2, "{b:?}");
    // Carga necesaria: orificio de 0,6 m a contrapresión del agua exterior.
    let head = k.node_head(0) - 10.0;
    assert!(head > 0.0 && head < 0.3, "{head}");
}

/// Calle con pendiente: entra caudal por el oeste, un sumidero lo toma y la red
/// lo devuelve al terreno aguas abajo.
#[test]
fn water_goes_down_the_inlet_and_comes_back_at_the_outfall() {
    let _g = serial();
    let mut g = Grid::rectangular(60, 6, 1.0, 0.015, |x, y| {
        10.0 - 0.01 * x + 0.05 * (y - 2.5f64).abs()
    });
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 1);
    let mut n = Net::new();
    let a = n.chamber("A", [15.5, 5.5], 8.0, 9.9, Cover::Lid { diameter: 0.6 });
    let o = n.outfall("O", [45.5, 2.5], 9.5, Tailwater::Surface);
    n.pipe("T", a, o, 30.0, 0.4);
    n.0.nodes[0].invert = 8.7;
    n.0.nodes[1].invert = 9.56;
    let id = n.0.nodes[0].id;
    n.inlet(
        "S",
        [15.5, 2.5],
        id,
        InletKind::Grate {
            length: 1.0,
            width: 0.6,
            open_fraction: 0.5,
            curb: false,
        },
    );
    let q = Boundary::Discharge(TimeSeries::constant(0.06));
    let s = surface(&g, vec![q, Boundary::FreeFall], |_| 0.0);
    let (mut k, _d) = couple(s, &g, &n.0, 1200.0);
    k.run_until(1200.0, |_| {}).unwrap();
    let b = k.balance();
    // La red sale en contrapendiente: trabaja en carga y devuelve todo.
    let captured = k.connection_flow(0);
    assert!(captured > 0.01, "{captured}");
    assert!((k.link_flow(0) / captured - 1.0).abs() < 0.03);
    assert!(b.discharged > 0.7 * b.captured, "{b:?}");
    assert!((b.surface_inflow - 72.0).abs() < 1e-6);
    assert!(b.relative_error.abs() < 5e-3, "{b:?}");
    let (s, _) = k.finish().unwrap();
    assert!(s.ledger().relative_error(s.storage()).abs() < 1e-12);
}

/// Con un paso de red la mitad, el resultado casi no cambia.
#[test]
fn result_does_not_depend_on_the_network_step() {
    let _g = serial();
    let g = Grid::rectangular(10, 10, 1.0, 0.02, |_, _| 10.0);
    let run = |step_s: f64| {
        let mut n = Net::new();
        let a = n.chamber("A", [2.5, 5.5], 8.5, 10.0, Cover::Open { diameter: 0.6 });
        let o = n.outfall("O", [40.0, 5.5], 8.3, Tailwater::Free);
        n.pipe("T", a, o, 40.0, 0.3);
        let d = tempfile::tempdir().unwrap();
        let l = layout(&n.0, &g).unwrap();
        let settings = Settings {
            duration_s: 900.0,
            step_s,
            report_s: 60.0,
        };
        let s = surface(&g, vec![], |_| 0.5);
        let mut k = Coupled::new(s, &n.0, &l, d.path(), settings).unwrap();
        k.run_until(300.0, |_| {}).unwrap();
        k.surface.storage()
    };
    let (a, b, c) = (run(1.0), run(0.5), run(0.25));
    // De 50 m³ quedan unos 5; la diferencia baja con el paso.
    assert!((c - b).abs() < (b - a).abs(), "{a} {b} {c}");
    assert!((a - c).abs() < 0.005 * 50.0, "{a} {b} {c}");
}

/// Barrio chico con una tormenta que hace entrar en carga la red y después
/// escurre del todo: el error conjunto cumple el criterio de la hoja de ruta.
#[test]
fn a_whole_event_closes_the_joint_balance() {
    let _g = serial();
    let b = event(|_| true).unwrap();
    assert!(b.surcharged > 20.0 && b.captured > 20.0, "{b:?}");
    assert!(b.relative_error.abs() < 5e-3, "{b:?}");
}

/// La misma tormenta con los pasos hidráulicos en la placa de video.
#[test]
fn the_graphics_card_gives_the_same_joint_balance() {
    let _g = serial();
    let on_card = |s: &mut Solver| match hs_gpu::Device::open() {
        Ok(d) => {
            s.accelerate(|setup| Ok(Box::new(d.solver(setup)?)))
                .unwrap();
            true
        }
        Err(e) => {
            eprintln!("test omitido: {e}");
            false
        }
    };
    let Some(b) = event(on_card) else { return };
    let a = event(|_| true).unwrap();
    println!("{a:?}\n{b:?}");
    // El de la superficie es exacto: el error es el de la red en los dos.
    assert!((a.relative_error - b.relative_error).abs() < 5e-4);
    for (x, y) in [
        (a.captured, b.captured),
        (a.surcharged, b.surcharged),
        (a.surface_outflow, b.surface_outflow),
        (a.network_outflow, b.network_outflow),
    ] {
        assert!((x / y - 1.0).abs() < 5e-3, "{x} {y}");
    }
}

/// `prepare` puede cambiar el solver, o cancelar.
fn event(prepare: impl FnOnce(&mut Solver) -> bool) -> Option<Balance> {
    let mut g = Grid::rectangular(100, 30, 2.0, 0.02, |x, y| {
        20.0 - 0.006 * x + 0.01 * (y - 30.0f64).abs()
    });
    g.set_side(Side::East, 0);
    let mut n = Net::new();
    let mut last = None;
    for k in 0..5 {
        let x = 21.0 + 40.0 * k as f64;
        let z = 20.0 - 0.006 * x;
        let c = n.chamber(
            &format!("C{k}"),
            [x, 33.0],
            z - 1.4,
            z,
            Cover::Lid { diameter: 0.6 },
        );
        for (j, y) in [29.0, 31.0].iter().enumerate() {
            n.inlet(
                &format!("S{k}{j}"),
                [x, *y],
                c,
                InletKind::Curb {
                    length: 1.2,
                    height: 0.15,
                },
            );
        }
        if let Some(l) = last {
            n.pipe(&format!("T{k}"), l, c, 40.0, 0.3);
        }
        last = Some(c);
    }
    let o = n.outfall("O", [230.0, 33.0], 17.0, Tailwater::Free);
    n.pipe("T5", last.unwrap(), o, 40.0, 0.3);
    // Aporte de una cuenca vecina, el doble de lo que lleva el conducto.
    n.0.nodes[0].inflow = Some(
        TimeSeries::new(vec![
            (0.0, 0.0),
            (600.0, 0.15),
            (1500.0, 0.15),
            (2400.0, 0.0),
        ])
        .unwrap(),
    );
    let m = SurfaceMaterial {
        infiltration: InfiltrationModel::Impervious,
        depression_m: 0.0,
    };
    let rain = hs_hydrology::storm::uniform(60.0, 20.0).unwrap();
    let mut s = Solver::new(
        &g,
        Params::default(),
        vec![Boundary::FreeFall],
        vec![m],
        Some(rain),
    )
    .unwrap();
    if !prepare(&mut s) {
        return None;
    }
    let (mut k, _d) = couple(s, &g, &n.0, 7200.0);
    k.run_until(7200.0, |_| {}).unwrap();
    Some(k.balance())
}
