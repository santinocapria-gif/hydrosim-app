//! Balance de volumen y fuentes (lluvia, infiltración, techos, bordes).

mod common;

use common::*;
use hs_core::mass::MassTerm;
use hs_hydrology::excess::material_excess;
use hs_hydrology::storm::uniform;
use hs_mesh::{Grid, Side};
use hs_model::hydrology::{InfiltrationModel, MM, MM_H, Material};
use hs_surface::{Boundary, Order, Params, Solver, SurfaceMaterial, TimeSeries};

/// Terreno rugoso con lluvia, infiltración, obstáculos, entrada y salida: el
/// error relativo debe quedar en el redondeo (criterio: < 1e-8).
#[test]
fn volume_is_conserved_with_everything_on() {
    for order in [Order::First, Order::Second] {
        let mut g = Grid::rectangular(50, 40, 2.0, 0.05, |x, y| {
            100.0 - 0.02 * x + 0.3 * (0.35 * x).sin() * (0.5 * y).cos()
        });
        for c in [812, 813, 862, 863, 1200] {
            g.active[c] = false;
        }
        for c in 0..g.len() {
            g.material[c] = u16::from(c % 3 == 0);
        }
        g.set_side(Side::West, 0);
        g.set_side(Side::East, 1);
        let q = TimeSeries::new(vec![(0.0, 0.0), (600.0, 0.5), (1800.0, 0.0)]).unwrap();
        let mats = vec![
            impervious(),
            SurfaceMaterial {
                infiltration: InfiltrationModel::GreenAmpt {
                    suction_m: 0.1,
                    ks_m_s: 10.0 * MM_H,
                    deficit: 0.2,
                },
                depression_m: 3.0 * MM,
            },
        ];
        let p = Params {
            order,
            ..Params::default()
        };
        let mut s = Solver::new(
            &g,
            p,
            vec![Boundary::Discharge(q), Boundary::FreeFall],
            mats,
            Some(uniform(40.0, 20.0).unwrap()),
        )
        .unwrap();
        s.run_until(3600.0);
        let l = s.ledger();
        println!(
            "{order:?}: error relativo {:e}",
            l.relative_error(s.storage())
        );
        assert!(l.relative_error(s.storage()).abs() < 1e-11);
        // Entradas conocidas de antemano: 40 mm · área activa y ∫Q = 450 m³.
        let rain = 0.040 * g.active_cells() as f64 * 4.0;
        assert!((l.total(MassTerm::Precipitation) / rain - 1.0).abs() < 1e-12);
        assert!((l.total(MassTerm::BoundaryInflow) / 450.0 - 1.0).abs() < 1e-3);
        assert!(l.total(MassTerm::Infiltration) > 0.0);
        assert!(l.total(MassTerm::BoundaryOutflow) > 0.0);
        assert!((0..g.len()).all(|c| s.depth(c) >= 0.0));
    }
}

/// Lluvia sobre un plano impermeable (onda cinemática): caudal de equilibrio
/// y ascenso q(t) = α·(i·t)^(5/3) hasta el tiempo de concentración.
#[test]
fn rain_on_plane_follows_kinematic_wave() {
    let (l, slope, n, i) = (100.0, 0.02f64, 0.05, 60.0 * MM_H);
    let mut g = Grid::rectangular(50, 1, 2.0, n, |x, _| 10.0 - slope * x);
    g.set_side(Side::East, 0);
    let b = vec![Boundary::NormalDepth { slope }];
    let rain = uniform(60.0, 60.0).unwrap();
    let mut s = Solver::new(&g, Params::default(), b, vec![impervious()], Some(rain)).unwrap();
    let alpha = slope.sqrt() / n;
    let tc = (l / (alpha * i.powf(2.0 / 3.0))).powf(0.6);
    let q_at = |s: &mut Solver, t: f64| {
        s.run_until(t - 5.0);
        let v = s.ledger().total(MassTerm::BoundaryOutflow);
        s.run_until(t + 5.0);
        (s.ledger().total(MassTerm::BoundaryOutflow) - v) / 10.0 / g.dx
    };
    for f in [0.4, 0.6, 0.8] {
        let q = q_at(&mut s, f * tc);
        let exact = alpha * (i * f * tc).powf(5.0 / 3.0);
        println!("t/tc = {f}: {:.2} %", (q / exact - 1.0) * 100.0);
        assert!((q / exact - 1.0).abs() < 0.03);
    }
    let q = q_at(&mut s, 2.0 * tc);
    assert!(
        (q / (i * l) - 1.0).abs() < 0.002,
        "equilibrio {}",
        q / (i * l)
    );
}

/// En una cubeta cerrada y plana la infiltración 2D da lo mismo que el
/// balance vertical de `hs-hydrology` (contrastado con SWMM).
#[test]
fn infiltration_matches_vertical_balance() {
    let inf = InfiltrationModel::Horton {
        f0_m_s: 80.0 * MM_H,
        fmin_m_s: 10.0 * MM_H,
        decay_1_s: 4.0 / 3600.0,
        dry_time_s: 7.0 * 86400.0,
        max_total_m: None,
    };
    let g = Grid::rectangular(8, 8, 1.0, 0.03, |_, _| 0.0);
    let rain = uniform(60.0, 60.0).unwrap();
    let m = SurfaceMaterial {
        infiltration: inf,
        depression_m: 1.0, // todo queda retenido: igual que el balance puntual
    };
    let mut s = Solver::new(&g, Params::default(), vec![], vec![m], Some(rain.clone())).unwrap();
    s.run_until(3600.0);
    let reference = material_excess(
        &Material {
            id: Default::default(),
            name: "m".into(),
            manning_n: 0.03,
            depression_m: 1.0,
            infiltration: inf,
            source: String::new(),
        },
        &rain,
        1.0,
    )
    .unwrap();
    let f = s.ledger().total(MassTerm::Infiltration) / 64.0;
    assert!((f / reference.infiltration - 1.0).abs() < 1e-3, "{f}");
}

/// Un material que infiltra más de lo que llueve no saca agua que no hay.
#[test]
fn infiltration_never_exceeds_available_water() {
    let g = Grid::rectangular(5, 5, 1.0, 0.03, |x, _| 0.1 * x);
    let m = SurfaceMaterial {
        infiltration: InfiltrationModel::Constant {
            rate_m_s: 500.0 * MM_H,
        },
        depression_m: 0.0,
    };
    let mut s = Solver::new(
        &g,
        Params::default(),
        vec![],
        vec![m],
        Some(uniform(10.0, 10.0).unwrap()),
    )
    .unwrap();
    s.set_state(|_| [0.002, 0.0, 0.0]);
    s.run_until(1200.0);
    assert!(s.storage() < 1e-12);
    let inf = s.ledger().total(MassTerm::Infiltration);
    assert!((inf - 25.0 * 0.012).abs() < 1e-12, "{inf}");
}

/// Un nivel impuesto llena una cubeta hasta ese nivel. El vaivén sólo se
/// amortigua por fricción (v ∝ 1/t), por eso el fondo es muy rugoso.
#[test]
fn stage_boundary_fills_to_level() {
    let mut g = Grid::rectangular(30, 5, 1.0, 0.3, |x, _| 0.01 * x);
    g.set_side(Side::West, 0);
    let b = vec![Boundary::Stage(TimeSeries::constant(1.0))];
    let mut s = solver(&g, b, Order::Second);
    s.run_until(3000.0);
    for c in 0..g.len() {
        let e = s.depth(c) + g.z[c] - 1.0;
        assert!(e.abs() < 2e-3, "celda {c}: {e:e}, v {:e}", s.speed(c));
    }
    assert!(s.ledger().relative_error(s.storage()).abs() < 1e-11);
}

/// El agua que entra por un nivel impuesto no trae velocidad a lo largo del
/// borde. Si copiara la del interior, una celda de esquina, que recibe por una
/// cara y entrega por la otra, se aceleraría sin límite.
#[test]
fn stage_inflow_at_a_corner_does_not_feed_momentum() {
    let mut g = Grid::rectangular(20, 10, 10.0, 0.03, |x, _| -0.002 * x);
    g.set_side(Side::West, 0);
    let corner = g.nx * (g.ny - 1);
    g.faces.push(hs_mesh::BoundaryFace {
        cell: corner as u32,
        side: Side::South,
        boundary: 0,
    });
    let level = TimeSeries::new(vec![(0.0, 0.0), (3000.0, 0.6)]).unwrap();
    let mut s = solver(&g, vec![Boundary::Stage(level)], Order::Second);
    // Con toda la carga convertida en velocidad no se pasa de √(2gΔH).
    let limit = (2.0 * 9.81 * (0.6 + 0.4_f64)).sqrt();
    while s.time() < 6000.0 && s.diagnostics().steps < 20_000 {
        s.step(6000.0 - s.time());
        let v = s.speed(corner);
        assert!(v < limit, "t={} v={v}", s.time());
    }
    assert!(s.time() >= 6000.0, "se estancó en t={}", s.time());
    assert!(s.ledger().relative_error(s.storage()).abs() < 1e-11);
}

/// El dominio casi nunca llena el rectángulo de la malla: el agua tiene que
/// entrar igual por un borde que da a celdas fuera del dominio.
#[test]
fn inflow_enters_next_to_cells_outside_the_domain() {
    for side in [Side::West, Side::East, Side::North, Side::South] {
        for (b, level) in [
            (Boundary::Discharge(TimeSeries::constant(2.0)), false),
            (Boundary::Stage(TimeSeries::constant(0.5)), true),
        ] {
            let mut g = Grid::rectangular(12, 12, 2.0, 0.03, |_, _| 0.0);
            let n = g.nx;
            for c in 0..g.len() {
                let (i, j) = (c % n, c / n);
                g.active[c] = (1..n - 1).contains(&i) && (1..n - 1).contains(&j);
            }
            for k in 1..n - 1 {
                let cell = match side {
                    Side::West => k * n + 1,
                    Side::East => k * n + n - 2,
                    Side::North => n + k,
                    Side::South => (n - 2) * n + k,
                };
                g.faces.push(hs_mesh::BoundaryFace {
                    cell: cell as u32,
                    side,
                    boundary: 0,
                });
            }
            let mut s = solver(&g, vec![b], Order::Second);
            s.run_until(60.0);
            let [entered, _] = s.boundary_volume(0);
            if level {
                assert!(entered > 50.0, "{side:?}, nivel: entraron {entered} m³");
            } else {
                assert!((entered - 120.0).abs() < 1e-9, "{side:?}: {entered} m³");
            }
            assert!(s.ledger().relative_error(s.storage()).abs() < 1e-11);
        }
    }
}

/// Llenar de golpe una cubeta seca con un nivel impuesto: el agua entra a lo
/// sumo en régimen crítico y su frente no pasa de tres veces esa velocidad.
#[test]
fn sudden_stage_does_not_run_away() {
    let mut g = Grid::rectangular(10, 10, 2.0, 0.1, |_, _| 0.0);
    g.set_side(Side::West, 0);
    let b = vec![Boundary::Stage(TimeSeries::constant(0.5))];
    let mut s = solver(&g, b, Order::Second);
    let limit = 3.0 * (hs_surface::G * 0.5).sqrt();
    while s.time() < 600.0 {
        s.step(600.0 - s.time());
        let v = (0..g.len()).map(|c| s.speed(c)).fold(0.0, f64::max);
        assert!(v < limit, "t={}: {v} m/s", s.time());
    }
    for c in 0..g.len() {
        assert!((s.depth(c) - 0.5).abs() < 0.02, "{}", s.depth(c));
    }
}

/// Quitar no deja tirantes negativos, y todo lo movido queda en el libro.
#[test]
fn point_exchange_is_bounded_and_recorded() {
    let g = Grid::rectangular(10, 10, 2.0, 0.03, |_, _| 1.0);
    let mut s = Solver::new(&g, Params::default(), vec![], vec![impervious()], None).unwrap();
    s.set_state(|_| [0.1, 0.0, 0.0]);
    let start = s.storage();
    assert!((s.exchange(5, -1.0) + 0.4).abs() < 1e-12);
    assert_eq!(s.depth(5), 0.0);
    assert!((s.exchange(50, 3.0) - 3.0).abs() < 1e-12);
    assert!((s.storage() - start - 2.6).abs() < 1e-9);
    s.run_until(30.0);
    let l = s.ledger();
    assert!((l.total(MassTerm::NetworkInflow) - 3.0).abs() < 1e-12);
    assert!((l.total(MassTerm::NetworkOutflow) - 0.4).abs() < 1e-12);
    assert!(l.relative_error(s.storage()).abs() < 1e-12);
}
