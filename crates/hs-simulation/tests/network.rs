//! Corridas con red de drenaje, del proyecto a los resultados en disco.

mod common;

use common::{X0, Y0, project};
use hs_gis::Crs;
use hs_model::Project;
use hs_model::network::*;
use hs_model::surface::TimeSeries;
use hs_simulation::results::*;
use hs_simulation::{Job, prepare, run};
use std::sync::{Mutex, MutexGuard};
use uuid::Uuid;

/// SWMM admite una sola simulación por proceso.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Dos cámaras con bocas de cordón al borde este y una descarga libre.
fn with_network(p: &mut Project) {
    let crs = Crs::from_epsg(5347).unwrap();
    let mut n = Network::new("Pluvial", crs.label(), crs.wkt.clone());
    let ground = |x: f64| 50.0 - 0.01 * x;
    let mut chamber = |name: &str, x: f64| {
        let id = n.new_id();
        n.nodes.push(Node {
            id,
            name: name.into(),
            position: [X0 + x, Y0 + 31.0],
            invert: ground(x) - 1.5,
            initial_depth: 0.0,
            inflow: None,
            kind: NodeKind::Chamber {
                rim: ground(x),
                area: 1.13,
                cover: Cover::Lid { diameter: 0.6 },
            },
        });
        id
    };
    let (a, b) = (chamber("C1", 45.0), chamber("C2", 75.0));
    let o = n.new_id();
    n.nodes.push(Node {
        id: o,
        name: "D1".into(),
        position: [X0 + 105.0, Y0 + 31.0],
        invert: 47.4,
        initial_depth: 0.0,
        inflow: None,
        kind: NodeKind::Outfall {
            tailwater: Tailwater::Free,
            flap: false,
        },
    });
    for (name, from, to) in [("T1", a, b), ("T2", b, o)] {
        let id = n.new_id();
        n.links.push(Link {
            id,
            name: name.into(),
            from,
            to,
            kind: LinkKind::Conduit(Conduit {
                length: 30.0,
                section: Section::Circular { diameter: 0.3 },
                ..Default::default()
            }),
        });
    }
    for (k, (node, x)) in [(a, 45.0), (a, 47.0), (b, 75.0), (b, 77.0)]
        .into_iter()
        .enumerate()
    {
        let id = n.new_id();
        n.inlets.push(Inlet {
            id,
            name: format!("S{}", k + 1),
            position: [X0 + x, Y0 + 29.0],
            node,
            kind: InletKind::Curb {
                length: 2.0,
                height: 0.15,
            },
            clogging: 0.0,
        });
    }
    p.surface_models[0].network = Some(n.id);
    p.networks.push(n);
    p.validate().unwrap();
}

fn job(root: &std::path::Path, change: impl FnOnce(&mut Project)) -> Job {
    let (mut p, id): (Project, Uuid) = project(root);
    with_network(&mut p);
    change(&mut p);
    Job::new(root.into(), &p, id).unwrap()
}

#[test]
fn a_coupled_run_writes_consistent_results() {
    let _g = serial();
    let d = tempfile::tempdir().unwrap();
    let job = job(d.path(), |_| {});
    let text = serde_json::to_string(&job).unwrap();
    assert_eq!(serde_json::from_str::<Job>(&text).unwrap(), job);
    let out = runs_dir(d.path()).join("a");
    let mut last = None;
    let s = run(&job, &out, |_, _| {}, |p| last = Some(p)).unwrap();
    assert_eq!(last.unwrap().time_s, 1500.0);
    assert!(s.warnings.is_empty(), "{:?}", s.warnings);

    let n = s.network.as_ref().unwrap();
    let b = n.balance;
    assert!((b.rain - 96.0).abs() < 1e-9);
    assert!(
        b.captured > 3.0 && b.network_outflow > 0.8 * b.captured,
        "{b:?}"
    );
    assert!(b.relative_error.abs() < 5e-3, "{b:?}");
    // Lo que la superficie anota como entregado es lo que captan las bocas.
    assert!((s.balance.to_network - b.captured).abs() < 1e-9);
    assert!(s.balance.relative_error.abs() < 1e-11);
    let sum: f64 = n.openings.iter().map(|o| o.captured).sum();
    assert!((sum - b.captured).abs() < 1e-9);

    let r = &list_runs(d.path())[0];
    assert_eq!(r.summary, s);
    // La integral de cada tabla es el volumen del resumen.
    let (head, cols) = r.table(EXCHANGE_FILE).unwrap();
    assert_eq!(head, ["tiempo_s", "S1", "S2", "S3", "S4", "C1", "C2"]);
    for (o, col) in n.openings.iter().zip(&cols[1..]) {
        let (mut v, mut t0) = (0.0, 0.0);
        for (t, q) in cols[0].iter().zip(col) {
            v += q * (t - t0);
            t0 = *t;
        }
        assert!((v - (o.captured - o.returned)).abs() < 1e-9, "{}", o.name);
    }
    let (head, cols) = r.table(LEVELS_FILE).unwrap();
    assert_eq!(head, ["tiempo_s", "C1", "C2", "D1"]);
    let top = cols[2].iter().copied().fold(f64::MIN, f64::max);
    assert!(top <= n.nodes[1].max_level + 1e-9 && top > n.nodes[1].invert);
    let (head, cols) = r.table(FLOWS_FILE).unwrap();
    assert_eq!(head, ["tiempo_s", "T1", "T2"]);
    assert!(cols[2].iter().any(|q| *q > 1e-3));
    for f in ["red.inp", "red.rpt", "red.out"] {
        assert!(out.join(f).exists(), "{f}");
    }
}

/// Con las bocas tapadas y tapas estancas, la superficie es la misma que sin red.
#[test]
fn a_disconnected_network_does_not_change_the_surface() {
    let _g = serial();
    let d = tempfile::tempdir().unwrap();
    let coupled = job(d.path(), |p| {
        for i in &mut p.networks[0].inlets {
            i.clogging = 1.0;
        }
        for n in &mut p.networks[0].nodes {
            if let NodeKind::Chamber { cover, .. } = &mut n.kind {
                *cover = Cover::Sealed;
            }
        }
    });
    let alone = job(d.path(), |p| p.surface_models[0].network = None);
    let a = run(&coupled, &d.path().join("a"), |_, _| {}, |_| {}).unwrap();
    let b = run(&alone, &d.path().join("b"), |_, _| {}, |_| {}).unwrap();
    assert!(b.network.is_none() && alone.project.networks.is_empty());
    assert_eq!(a.balance.to_network, 0.0);
    // Los pasos cortan en las ventanas de la red: iguales salvo ese detalle.
    assert!((a.balance.outflow / b.balance.outflow - 1.0).abs() < 1e-3);
    assert!((a.max_depth / b.max_depth - 1.0).abs() < 1e-2);
}

/// Sin tormenta, un caudal en la red alcanza para tener agua.
#[test]
fn a_network_in_another_crs_with_its_own_inflow() {
    let _g = serial();
    let d = tempfile::tempdir().unwrap();
    let base = job(d.path(), |_| {});
    let j = job(d.path(), |p| {
        p.surface_models[0].storm = None;
        let n = &mut p.networks[0];
        n.nodes[0].inflow = Some(TimeSeries::constant(0.25));
        let (from, to) = (Crs::from_epsg(5347).unwrap(), Crs::from_epsg(5346).unwrap());
        let nodes = n.nodes.iter_mut().map(|k| &mut k.position);
        for q in nodes.chain(n.inlets.iter_mut().map(|i| &mut i.position)) {
            let (mut x, mut y) = ([q[0]], [q[1]]);
            hs_gis::crs::transform(&from, &to, &mut x, &mut y).unwrap();
            *q = [x[0], y[0]];
        }
        (n.crs_wkt, n.crs_label) = (to.wkt.clone(), to.label());
    });
    let (a, b) = (prepare(&base).unwrap(), prepare(&j).unwrap());
    assert_eq!(a.network.unwrap().layout, b.network.unwrap().layout);
    assert!(b.warnings.iter().any(|w| w.contains("transformó")));
    // El conducto no lleva 250 l/s: el resto sale a la calle.
    let s = run(&j, &d.path().join("a"), |_, _| {}, |_| {}).unwrap();
    let n = s.network.unwrap();
    assert!(n.balance.surcharged > 100.0, "{:?}", n.balance);
    assert!(n.balance.relative_error.abs() < 5e-3, "{:?}", n.balance);
    assert!((s.balance.from_network - n.balance.surcharged).abs() < 0.5);
    assert!(n.links[0].max_fill.unwrap() > 0.99);
}

#[test]
fn explains_what_is_wrong_with_the_network() {
    let d = tempfile::tempdir().unwrap();
    let error = |f: &dyn Fn(&mut Network)| {
        let j = job(d.path(), |p| f(&mut p.networks[0]));
        prepare(&j).err().unwrap().to_string()
    };
    let e = error(&|n| {
        n.links.pop();
    });
    assert!(e.contains("Pluvial") && e.contains("D1"), "{e}");
    let j = job(d.path(), |p| {
        p.surface_models[0].network_step_s = Some(30.0);
        for n in &mut p.networks[0].nodes {
            n.position[0] += 10_000.0;
        }
        for i in &mut p.networks[0].inlets {
            i.position[0] += 10_000.0;
        }
    });
    let w = prepare(&j).unwrap().warnings;
    for text in [
        "Sumideros fuera",
        "Cámaras fuera",
        "ninguna boca",
        "paso de la red",
    ] {
        assert!(w.iter().any(|k| k.contains(text)), "{text}: {w:?}");
    }
}

/// Los resúmenes de la Fase 4 no tienen datos de red.
#[test]
fn summaries_without_network_still_open() {
    let _g = serial();
    let d = tempfile::tempdir().unwrap();
    let j = job(d.path(), |p| p.surface_models[0].network = None);
    let out = d.path().join("a");
    run(&j, &out, |_, _| {}, |_| {}).unwrap();
    let file = out.join(SUMMARY_FILE);
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("network").unwrap();
    for k in ["from_network", "to_network"] {
        v["balance"].as_object_mut().unwrap().remove(k).unwrap();
    }
    std::fs::write(&file, v.to_string()).unwrap();
    assert!(Run::open(&out).unwrap().summary.network.is_none());
}
