//! Ida y vuelta entre la red del proyecto y el motor.

use hs_model::network::*;
use hs_model::surface::TimeSeries;
use hs_network::inp::{HEADROOM, InpOptions, read, read_text, write};
use hs_network::{ObjectKind, SwmmEngine, SwmmMassBalance};
use std::collections::HashSet;
use std::sync::Mutex;

static SERIAL: Mutex<()> = Mutex::new(());

fn chamber(rim: f64, area: f64) -> NodeKind {
    NodeKind::Chamber {
        rim,
        area,
        cover: Cover::Lid { diameter: 0.6 },
    }
}

struct Build(Network);

impl Build {
    fn new() -> Self {
        Self(Network::new("Red", String::new(), String::new()))
    }

    fn node(&mut self, name: &str, invert: f64, kind: NodeKind) -> u32 {
        let id = self.0.new_id();
        self.0.nodes.push(Node {
            id,
            name: name.into(),
            position: [10.0 * id as f64, 5.0],
            invert,
            initial_depth: 0.0,
            inflow: None,
            kind,
        });
        id
    }

    fn link(&mut self, name: &str, from: u32, to: u32, kind: LinkKind) {
        let id = self.0.new_id();
        self.0.links.push(Link {
            id,
            name: name.into(),
            from,
            to,
            kind,
        });
    }
}

fn options(duration_s: f64) -> InpOptions {
    InpOptions {
        duration_s,
        step_s: 1.0,
        report_s: 60.0,
        surcharge: HashSet::new(),
        max_segment_m: None,
    }
}

/// Corre y llama `each(motor, t)` tras cada paso.
fn run(n: &Network, o: &InpOptions, mut each: impl FnMut(&mut SwmmEngine, f64)) -> SwmmMassBalance {
    // Con acentos, como en `C:\Users\José`.
    let d = tempfile::Builder::new()
        .prefix("año José ")
        .tempdir()
        .unwrap();
    let inp = d.path().join("red.inp");
    let text = write(n, o).unwrap();
    std::fs::write(&inp, &text).unwrap();
    let mut e = SwmmEngine::open(&inp, &d.path().join("r.rpt"), &d.path().join("r.out"))
        .unwrap_or_else(|e| {
            panic!(
                "{e}\n{text}\n{}",
                std::fs::read_to_string(d.path().join("r.rpt")).unwrap_or_default()
            )
        });
    e.start(false).unwrap();
    while let Some(t) = e.step().unwrap() {
        each(&mut e, t);
    }
    e.end().unwrap()
}

/// Conducto de 0,6 m con 0,5 % y un caudal menor que el de sección llena.
fn single_pipe(conduit: Conduit, q: f64) -> Network {
    let mut b = Build::new();
    let a = b.node("A", 10.0, chamber(13.0, 1.13));
    let o = b.node(
        "O",
        9.5,
        NodeKind::Outfall {
            tailwater: Tailwater::Normal,
            flap: false,
        },
    );
    b.0.nodes[0].inflow = Some(TimeSeries::constant(q));
    b.link("T", a, o, LinkKind::Conduit(conduit));
    b.0
}

fn pipe() -> Conduit {
    Conduit {
        length: 100.0,
        section: Section::Circular { diameter: 0.6 },
        ..Default::default()
    }
}

/// En régimen permanente el conducto lleva el caudal que entra y, lejos de los
/// extremos, con el tirante normal de Manning.
#[test]
fn steady_flow_matches_manning() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // Medio lleno: A = πD²/8, R = D/4.
    let (d, s): (f64, f64) = (0.6, 0.005);
    let q = std::f64::consts::PI * d * d / 8.0 * (d / 4.0).powf(2.0 / 3.0) * s.sqrt() / 0.013;
    let (mut flow, mut depth, mut stored) = (0.0, 0.0, 0.0);
    let mb = run(&single_pipe(pipe(), q), &options(3600.0), |e, _| {
        flow = e.link_flow(0);
        depth = e.link_depth(0);
        stored = e.storage();
    });
    assert!((flow / q - 1.0).abs() < 1e-3, "{flow} vs {q}");
    assert!((depth / 0.3 - 1.0).abs() < 0.02, "{depth}");
    // Agua guardada: el conducto a medio llenar más el pozo.
    let pipe = std::f64::consts::PI * d * d / 8.0 * 100.0;
    let expected = pipe + 1.13 * 0.3;
    assert!(
        (stored / expected - 1.0).abs() < 0.05,
        "{stored} vs {expected}"
    );
    // Hallazgo: el error de continuidad de SWMM es el agua de la mitad del
    // conducto que da a la descarga. El caudal del enlace es uno solo y esa
    // mitad no pertenece a ningún nodo: aparece al llenarse y desaparece al
    // vaciarse. No crece con la duración.
    let created = -mb.flow_routing_pct as f64 / 100.0 * q * 3600.0;
    assert!(
        (created / (0.5 * pipe) - 1.0).abs() < 0.05,
        "{created} vs {}",
        0.5 * pipe
    );
}

/// Conducto lleno entre dos niveles: el desnivel es la pérdida por fricción de
/// Manning, con o sin división en tramos. La ranura de Preissmann agranda la
/// sección con la carga, así que la pérdida queda algo por debajo.
#[test]
fn pressurized_flow_matches_manning() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let q = 0.5;
    let mut n = single_pipe(pipe(), q);
    n.nodes[1].kind = NodeKind::Outfall {
        tailwater: Tailwater::Fixed(11.0),
        flap: false,
    };
    let mut o = options(3600.0);
    o.surcharge.insert(n.nodes[0].id);
    let area = std::f64::consts::PI * 0.09;
    let slope = (q * 0.013 / (area * 0.15f64.powf(2.0 / 3.0))).powi(2);
    for (max_segment_m, step_s) in [(None, 1.0), (Some(10.0), 1.0), (Some(10.0), 0.25)] {
        o.max_segment_m = max_segment_m;
        o.step_s = step_s;
        let (mut head, mut flow) = (0.0, 0.0);
        run(&n, &o, |e, _| {
            head = e.node_head(0);
            flow = e.link_flow(0);
        });
        let loss = head - 11.0;
        assert!((flow / q - 1.0).abs() < 1e-3, "{flow}");
        assert!(
            (loss / (100.0 * slope) - 1.0).abs() < 0.05,
            "{max_segment_m:?}: {loss}"
        );
    }
}

/// Los tramos en que se divide un conducto suman su largo y su desnivel, y las
/// pérdidas localizadas quedan en las puntas.
#[test]
fn a_split_conduit_keeps_length_and_drop() {
    let mut c = pipe();
    c.length = 35.0;
    let n = single_pipe(c, 0.1);
    let mut o = options(60.0);
    o.max_segment_m = Some(10.0);
    let text = write(&n, &o).unwrap();
    let pipes: Vec<Vec<&str>> = text
        .split("[CONDUITS]")
        .nth(1)
        .unwrap()
        .split("\n[")
        .next()
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("T~"))
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(pipes.len(), 4);
    let total: f64 = pipes.iter().map(|r| r[3].parse::<f64>().unwrap()).sum();
    assert!((total - 35.0).abs() < 1e-6);
    // Cada tramo empieza donde termina el anterior.
    for w in pipes.windows(2) {
        assert_eq!(w[0][2], w[1][1]);
    }
    let z: Vec<f64> = text
        .lines()
        .filter(|l| l.starts_with("T~n") && l.contains("FUNCTIONAL"))
        .map(|l| l.split_whitespace().nth(1).unwrap().parse().unwrap())
        .collect();
    assert_eq!(z.len(), 3);
    let (a, b) = (n.nodes[0].invert, n.nodes[1].invert);
    for (k, z) in z.iter().enumerate() {
        let r = (k + 1) as f64 / 4.0;
        assert!((z - (a + r * (b - a))).abs() < 1e-6, "{z}");
    }
}

/// Un depósito que ocupa la mitad del conducto le quita más de la mitad de
/// capacidad y la cámara sube.
#[test]
fn blockage_reduces_capacity() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let level = |blockage, section| {
        let c = Conduit {
            blockage,
            section,
            ..pipe()
        };
        let mut depth = 0.0;
        run(&single_pipe(c, 0.15), &options(1800.0), |e, _| {
            depth = e.node_depth(0)
        });
        depth
    };
    for section in [
        Section::Circular { diameter: 0.6 },
        Section::RectClosed {
            height: 0.5,
            width: 0.5,
        },
    ] {
        let (clean, dirty) = (level(0.0, section), level(0.5, section));
        assert!(clean < 0.5 && dirty > clean + 0.2, "{clean} {dirty}");
    }
}

#[test]
fn a_conduit_can_fail_during_the_run() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let c = Conduit {
        closed_from: Some(600.0),
        ..pipe()
    };
    let (mut before, mut after) = (0.0f64, 0.0f64);
    run(&single_pipe(c, 0.05), &options(900.0), |e, t| {
        if t > 500.0 && t < 599.0 {
            before = before.max(e.link_flow(0));
        } else if t > 602.0 {
            after = after.max(e.link_flow(0).abs());
        }
    });
    assert!(before > 0.045 && after == 0.0, "{before} {after}");
}

/// Sin acoplar, lo que pasa la tapa se pierde como desborde; con carga
/// permitida, el nivel sube.
#[test]
fn surcharge_depends_on_the_cover() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut n = single_pipe(pipe(), 2.0);
    let mut o = options(600.0);
    let peak = |n: &Network, o: &InpOptions| {
        let (mut depth, mut lost) = (0.0f64, 0.0f64);
        run(n, o, |e, _| {
            depth = depth.max(e.node_depth(0));
            lost = lost.max(e.node_overflow(0));
        });
        (depth, lost)
    };
    let (depth, lost) = peak(&n, &o);
    assert!((depth - 3.0).abs() < 1e-3 && lost > 0.1, "{depth} {lost}");
    o.surcharge.insert(n.nodes[0].id);
    let (depth, _) = peak(&n, &o);
    assert!(depth > 5.0 && depth <= 3.0 + HEADROOM + 1e-3, "{depth}");
    o.surcharge.clear();
    n.nodes[0].kind = NodeKind::Chamber {
        rim: 13.0,
        area: 1.13,
        cover: Cover::Sealed,
    };
    assert!(peak(&n, &o).0 > 5.0);
}

/// Todos los elementos: SWMM los acepta y al releer el archivo queda la misma
/// red.
#[test]
fn every_element_survives_the_round_trip() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Build::new();
    let a = b.node("A", 10.0, chamber(13.0, 2.0));
    let r = b.node(
        "Reservorio",
        9.0,
        NodeKind::Basin {
            rim: 12.0,
            curve: vec![(0.0, 50.0), (1.0, 80.0), (2.0, 100.0)],
        },
    );
    let c = b.node("C", 9.0, chamber(12.0, 1.0));
    let p = b.node("P", 9.5, chamber(13.0, 1.0));
    let outfall = |b: &mut Build, name: &str, invert, tailwater| {
        b.node(
            name,
            invert,
            NodeKind::Outfall {
                tailwater,
                flap: name == "O2",
            },
        )
    };
    let o1 = outfall(&mut b, "O1", 8.0, Tailwater::Free);
    let o2 = outfall(&mut b, "O2", 9.0, Tailwater::Fixed(9.2));
    let o3 = outfall(
        &mut b,
        "O3",
        8.0,
        Tailwater::Series(TimeSeries::new(vec![(0.0, 8.1), (600.0, 8.4)]).unwrap()),
    );
    b.0.nodes[0].initial_depth = 0.25;
    b.0.nodes[0].inflow = Some(TimeSeries::new(vec![(0.0, 0.0), (300.0, 0.2)]).unwrap());
    b.link(
        "T1",
        a,
        r,
        LinkKind::Conduit(Conduit {
            offsets: [0.1, 0.5],
            losses: [0.5, 1.0],
            barrels: 2,
            flap: true,
            ..pipe()
        }),
    );
    b.link(
        "V1",
        r,
        c,
        LinkKind::Weir {
            crest: 1.0,
            height: 0.8,
            width: 2.0,
            coefficient: 1.8,
            flap: false,
        },
    );
    b.link(
        "OR1",
        r,
        c,
        LinkKind::Orifice {
            crest: 0.2,
            bottom: false,
            height: 0.3,
            width: Some(0.4),
            coefficient: 0.65,
            flap: true,
        },
    );
    b.link(
        "B1",
        c,
        p,
        LinkKind::Pump {
            curve: vec![(0.0, 0.05), (5.0, 0.0)],
            start_depth: 0.8,
            stop_depth: 0.2,
        },
    );
    let shape = |section| {
        LinkKind::Conduit(Conduit {
            section,
            ..Default::default()
        })
    };
    b.link("T2", c, o1, shape(Section::Egg { height: 0.6 }));
    b.link(
        "T3",
        p,
        o2,
        shape(Section::Trapezoidal {
            height: 1.0,
            bottom: 0.5,
            left: 1.0,
            right: 2.0,
        }),
    );
    b.link(
        "T4",
        p,
        o3,
        shape(Section::RectOpen {
            height: 0.5,
            width: 0.7,
        }),
    );
    let n = b.0;
    let o = options(1200.0);
    let mut nodes = 0;
    run(&n, &o, |e, _| nodes = e.count(ObjectKind::Node));
    assert_eq!(nodes, 7);

    let back = read(&write(&n, &o).unwrap(), "Red", String::new(), String::new()).unwrap();
    assert!(back.import_report.is_empty(), "{:?}", back.import_report);
    assert_eq!(back.links.len(), n.links.len());
    for l in &n.links {
        let k = back.links.iter().find(|k| k.name == l.name).unwrap();
        assert_eq!(k.kind, l.kind, "{}", l.name);
        let ends = |n: &Network, l: &Link| [l.from, l.to].map(|i| n.node(i).unwrap().name.clone());
        assert_eq!(ends(&back, k), ends(&n, l));
    }
    for a in &n.nodes {
        let k = back.node_named(&a.name).unwrap();
        assert_eq!(
            (k.position, k.invert, k.rim()),
            (a.position, a.invert, a.rim())
        );
        assert_eq!(k.initial_depth, a.initial_depth);
        for d in [0.0, 0.5, 1.7, 5.0] {
            assert_eq!(k.area_at(d), a.area_at(d), "{}", a.name);
        }
        // La serie se completa hasta el final, sin cambiar sus valores.
        match (&k.inflow, &a.inflow) {
            (Some(x), Some(y)) => {
                for t in [0.0, 100.0, 300.0, 1200.0] {
                    assert!((x.at(t) - y.at(t)).abs() < 1e-12);
                }
            }
            (x, y) => assert_eq!(x.is_some(), y.is_some()),
        }
    }
}

/// `.inp` escrito a mano en litros por segundo, con cotas en lugar de
/// desniveles y elementos sin equivalente.
#[test]
fn imports_foreign_files_and_reports_what_is_lost() {
    let text = "\
[OPTIONS]
FLOW_UNITS LPS
LINK_OFFSETS ELEVATION
START_DATE 03/01/2020
START_TIME 06:00:00
[JUNCTIONS]
;;nombre
\"Boca 1\" 10 2 0 0 0
J2 9 0 0 1 0
[OUTFALLS]
O 8 TIDAL Marea NO
[CONDUITS]
C1 \"Boca 1\" J2 40 0.013 10.2 * 0 0.3
C2 O J2 50 0.015 8 9 0 0
C3 J2 \"Boca 1\" 50 0.015 * * 0 0
[XSECTIONS]
C1 CIRCULAR 0.4 0 0 0
C2 FILLED_CIRCULAR 0.6 0.3 0 0
C3 ARCH 0.5 0.5 0 0
[INFLOWS]
\"Boca 1\" FLOW TS1 FLOW 1.0 2.0 5
[TIMESERIES]
TS1 03/01/2020 06:30 10
TS1 7.0 20
[SUBCATCHMENTS]
S1 P J2 1 50 100 1 0
";
    let n = read(text, "X", String::new(), String::new()).unwrap();
    let j1 = n.node_named("Boca_1").unwrap();
    assert_eq!(j1.rim(), Some(12.0));
    // (10 · 2 + 5) L/s a los 30 min; (20 · 2 + 5) a la hora.
    let q = j1.inflow.as_ref().unwrap();
    assert!((q.at(1800.0) - 0.025).abs() < 1e-12 && (q.at(3600.0) - 0.045).abs() < 1e-12);
    // Fuera de la serie, SWMM usa sólo el caudal base.
    assert!((q.at(0.0) - 0.005).abs() < 1e-12 && (q.at(4000.0) - 0.005).abs() < 1e-12);
    // Sin profundidad: corona del conducto más alto.
    assert_eq!(n.node_named("J2").unwrap().rim(), Some(9.6));
    let LinkKind::Conduit(c1) = &n.links[0].kind else {
        panic!()
    };
    assert!((c1.offsets[0] - 0.2).abs() < 1e-12 && c1.offsets[1] == 0.0);
    // C2 empezaba en la descarga: se invierte.
    assert_eq!(n.links[1].to, n.node_named("O").unwrap().id);
    let LinkKind::Conduit(c2) = &n.links[1].kind else {
        panic!()
    };
    assert!((c2.blockage - 0.5).abs() < 1e-12);
    assert_eq!(n.links.len(), 2);
    let r = n.import_report.join("\n");
    for w in [
        "C3 (ARCH)",
        "C1 (caudal máximo)",
        "TIDAL",
        "SUBCATCHMENTS",
        "coordenadas",
        "1,20 m",
    ] {
        assert!(r.contains(w), "falta '{w}' en:\n{r}");
    }
    n.validate_to_run().unwrap();
    let us = text.replace("LPS", "CFS");
    assert!(
        read(&us, "X", String::new(), String::new())
            .unwrap_err()
            .to_string()
            .contains("métricas")
    );
}

/// El ejemplo del repositorio también entra.
#[test]
fn imports_the_example() {
    let text = include_str!("../../../examples/swmm/red_simple.inp");
    let n = read(text, "Ejemplo", String::new(), String::new()).unwrap();
    assert_eq!((n.nodes.len(), n.links.len()), (4, 3));
    n.validate_to_run().unwrap();
}

#[test]
fn reads_windows_encoded_text() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("a.inp");
    std::fs::write(&f, b"[TITLE]\nDesag\xfce").unwrap();
    assert_eq!(read_text(&f).unwrap(), "[TITLE]\nDesagüe");
    std::fs::write(&f, "\u{feff}[TITLE]\nDesagüe").unwrap();
    assert!(read_text(&f).unwrap().ends_with("Desagüe"));
}
