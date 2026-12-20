//! Tests de integración con el motor SWMM real. Se ejecutan en serie porque
//! SWMM admite una sola simulación por proceso.

use hs_network::{ObjectKind, SwmmEngine, engine_version};
use std::path::PathBuf;
use std::sync::Mutex;

static SERIAL: Mutex<()> = Mutex::new(());

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/swmm/red_simple.inp")
}

fn run(extra_inflow: Option<(&str, f64)>) -> (hs_network::SwmmMassBalance, f64, usize) {
    let d = tempfile::tempdir().unwrap();
    let mut e =
        SwmmEngine::open(&example(), &d.path().join("r.rpt"), &d.path().join("r.out")).unwrap();
    e.start(false).unwrap();
    let node = extra_inflow.map(|(n, q)| (e.index_of(ObjectKind::Node, n).unwrap(), q));
    let outlink = e.index_of(ObjectKind::Link, "C3").unwrap();
    let mut peak = 0.0f64;
    let mut steps = 0;
    while let Some(_t) = e.step().unwrap() {
        if let Some((i, q)) = node {
            e.set_node_lateral_inflow(i, q).unwrap();
        }
        peak = peak.max(e.link_flow(outlink));
        steps += 1;
    }
    let mb = e.end().unwrap();
    (mb, peak, steps)
}

#[test]
fn version_is_5_2_4() {
    assert_eq!(engine_version(), 52004);
}

#[test]
fn example_runs_with_small_continuity_error() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mb, peak, steps) = run(None);
    assert!(steps > 100);
    assert!(peak > 0.05, "caudal pico sospechosamente bajo: {peak}");
    assert!(mb.runoff_pct.abs() < 1.0, "escorrentía: {mb:?}");
    assert!(mb.flow_routing_pct.abs() < 1.0, "ruteo: {mb:?}");
}

#[test]
fn api_lateral_inflow_increases_peak_and_keeps_balance() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (_, base_peak, _) = run(None);
    let (mb, peak, _) = run(Some(("J2", 0.05)));
    assert!(
        peak > base_peak + 0.04,
        "base {base_peak}, con aporte {peak}"
    );
    assert!(mb.flow_routing_pct.abs() < 1.0, "{mb:?}");
}

/// Hallazgo de Fase 1: si se extrae por API más volumen del que el nodo tiene,
/// SWMM registra la extracción completa en su balance pero la profundidad no
/// puede ser negativa → error de continuidad grande. El acoplamiento 1D/2D
/// DEBE limitar la extracción al volumen disponible (ver ARCHITECTURE §6).
#[test]
fn unlimited_negative_inflow_breaks_swmm_balance() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mb, _, _) = run(Some(("J1", -0.01)));
    assert!(
        mb.flow_routing_pct.abs() > 5.0,
        "se esperaba error grande: {mb:?}"
    );
}

#[test]
fn volume_limited_negative_inflow_keeps_balance() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let d = tempfile::tempdir().unwrap();
    let mut e =
        SwmmEngine::open(&example(), &d.path().join("r.rpt"), &d.path().join("r.out")).unwrap();
    e.start(false).unwrap();
    let j = e.index_of(ObjectKind::Node, "J3").unwrap();
    let dt = 5.0; // ROUTING_STEP del ejemplo; paso fijo máximo
    let mut extracted = 0.0;
    while let Some(_t) = e.step().unwrap() {
        // Las uniones de SWMM casi no almacenan volumen: el límite físico es
        // el caudal que entra al nodo. Nunca extraer más que una fracción.
        let q = (0.5 * e.node_total_inflow(j)).clamp(0.0, 0.01);
        e.set_node_lateral_inflow(j, -q).unwrap();
        extracted += q * dt;
    }
    let mb = e.end().unwrap();
    assert!(extracted > 1.0, "no se extrajo agua: {extracted}");
    assert!(mb.flow_routing_pct.abs() < 1.0, "{mb:?}");
}

#[test]
fn only_one_engine_per_process() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let d = tempfile::tempdir().unwrap();
    let a = SwmmEngine::open(&example(), &d.path().join("a.rpt"), &d.path().join("a.out")).unwrap();
    assert!(
        SwmmEngine::open(&example(), &d.path().join("b.rpt"), &d.path().join("b.out")).is_err()
    );
    drop(a);
    SwmmEngine::open(&example(), &d.path().join("c.rpt"), &d.path().join("c.out")).unwrap();
}
