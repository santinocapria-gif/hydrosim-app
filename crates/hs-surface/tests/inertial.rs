//! Ecuación inercial local y curva nivel–caudal.

mod common;

use common::*;
use hs_mesh::{Grid, Side};
use hs_surface::{Boundary, Equations, Params, RatingCurve, Solver, TimeSeries};

fn solver(g: &Grid, b: Vec<Boundary>, equations: Equations) -> Solver {
    let p = Params {
        equations,
        ..Params::default()
    };
    Solver::new(g, p, b, vec![impervious()], None).unwrap()
}

/// Con el lecho irregular, una isla y celdas bloqueadas, nada se mueve.
#[test]
fn lake_at_rest() {
    let mut g = Grid::rectangular(40, 30, 2.0, 0.03, |x, y| {
        500.0 + (0.3 * x).sin() * (0.4 * y).cos() + if x > 60.0 { 1.4 } else { 0.0 }
    });
    for c in [405, 406, 445, 446] {
        g.active[c] = false;
    }
    let mut s = solver(&g, vec![], Equations::LocalInertial);
    s.set_state(|c| [(500.6 - g.z[c]).max(0.0), 0.0, 0.0]);
    s.run_until(200.0);
    let v = (0..g.len()).map(|c| s.speed(c)).fold(0.0, f64::max);
    assert!(v < 1e-10, "{v:e}");
}

/// Canal largo con caudal constante: tirante normal de Manning y el agua que
/// entra es la que sale.
#[test]
fn channel_reaches_normal_depth() {
    let (slope, n, q) = (0.001, 0.03, 1.0);
    let hn = (q * n / f64::sqrt(slope)).powf(0.6);
    let mut g = Grid::rectangular(60, 3, 10.0, n, |x, _| 5.0 - slope * x);
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 1);
    let b = vec![
        Boundary::Discharge(TimeSeries::constant(q * 30.0)),
        Boundary::NormalDepth { slope },
    ];
    let mut s = solver(&g, b, Equations::LocalInertial);
    s.run_until(7200.0);
    for c in 65..115 {
        let e = s.depth(c) / hn - 1.0;
        assert!(e.abs() < 0.005, "celda {c}: {:.2} %", e * 100.0);
        assert!((s.velocity(c)[0] - q / hn).abs() < 0.01 * q / hn);
    }
    assert!(s.ledger().relative_error(s.storage()).abs() < 1e-11);
}

/// Una gota que cae en un plano se abre igual en las cuatro direcciones, y
/// casi igual en diagonal.
#[test]
fn spreads_evenly() {
    let n = 61;
    let g = Grid::rectangular(n, n, 5.0, 0.05, |_, _| 0.0);
    let mut s = solver(&g, vec![], Equations::LocalInertial);
    let mid = n / 2;
    s.set_state(|c| {
        let (i, j) = ((c % n) as f64 - mid as f64, (c / n) as f64 - mid as f64);
        [if i.hypot(j) < 6.5 { 1.0 } else { 0.0 }, 0.0, 0.0]
    });
    s.run_until(300.0);
    let at =
        |i: isize, j: isize| s.depth((mid as isize + j) as usize * n + (mid as isize + i) as usize);
    for k in [4, 8, 12, 16] {
        for (i, j) in [(-k, 0), (0, k), (0, -k)] {
            assert!((at(k, 0) - at(i, j)).abs() < 1e-12);
        }
    }
    let front = |f: &dyn Fn(isize) -> f64| (0..mid as isize).take_while(|k| f(*k) > 0.02).count();
    let straight = front(&|k| at(k, 0)) as f64;
    let diagonal = front(&|k| at(k, k)) as f64 * 2f64.sqrt();
    assert!(
        (straight / diagonal - 1.0).abs() < 0.12,
        "{straight} y {diagonal} celdas"
    );
}

/// Terreno rugoso con entrada, salida e isla: el volumen se conserva y no
/// quedan tirantes negativos.
#[test]
fn volume_is_conserved() {
    let mut g = Grid::rectangular(50, 40, 4.0, 0.04, |x, y| {
        2.0 - 0.01 * x + 0.3 * (0.1 * x).sin() * (0.13 * y).cos()
    });
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 1);
    for (b, name) in [
        (Boundary::FreeFall, "libre"),
        (Boundary::Stage(TimeSeries::constant(0.5)), "nivel"),
    ] {
        let inflow = TimeSeries::new(vec![(0.0, 0.0), (300.0, 20.0), (900.0, 0.0)]).unwrap();
        let mut s = solver(
            &g,
            vec![Boundary::Discharge(inflow), b],
            Equations::LocalInertial,
        );
        s.run_until(3600.0);
        assert!((0..g.len()).all(|c| s.depth(c) >= 0.0));
        let e = s.ledger().relative_error(s.storage());
        assert!(e.abs() < 1e-11, "{name}: {e:e}");
        assert!(s.boundary_volume(1)[1] > 100.0);
    }
}

/// En régimen permanente el nivel en el borde es el de la curva para el caudal
/// que pasa. Vale con las dos ecuaciones.
#[test]
fn rating_curve_controls_the_level() {
    let curve = RatingCurve {
        points: vec![(0.2, 0.0), (0.8, 6.0), (1.4, 30.0)],
    };
    for equations in [Equations::Full, Equations::LocalInertial] {
        let mut g = Grid::rectangular(30, 5, 4.0, 0.03, |_, _| 0.0);
        g.set_side(Side::West, 0);
        g.set_side(Side::East, 1);
        let b = vec![
            Boundary::Discharge(TimeSeries::constant(12.0)),
            Boundary::Rating(curve.clone()),
        ];
        let mut s = solver(&g, b, equations);
        s.run_until(7200.0);
        // 12 m³/s caen en el segundo tramo: 0,8 + 0,6·6/24.
        let level = s.depth(2 * g.nx + g.nx - 1);
        assert!((level - 0.95).abs() < 0.01, "{equations:?}: {level}");
        assert_eq!(s.diagnostics().above_curve_m, 0.0);
        assert!(s.ledger().relative_error(s.storage()).abs() < 1e-11);
    }
}

/// Más caudal que el de la curva: el nivel la pasa y queda registrado.
#[test]
fn water_above_the_curve_is_reported() {
    let mut g = Grid::rectangular(10, 2, 4.0, 0.03, |_, _| 0.0);
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 1);
    let b = vec![
        Boundary::Discharge(TimeSeries::constant(2.0)),
        Boundary::Rating(RatingCurve {
            points: vec![(0.0, 0.0), (0.5, 1.0)],
        }),
    ];
    let mut s = solver(&g, b, Equations::Full);
    s.run_until(600.0);
    assert!(s.diagnostics().above_curve_m > 0.5);
}

#[test]
fn rejects_bad_curves() {
    for points in [
        vec![(0.0, 0.0)],
        vec![(0.0, 1.0), (1.0, 2.0)],
        vec![(0.0, 0.0), (1.0, 2.0), (0.5, 3.0)],
        vec![(0.0, 0.0), (1.0, 2.0), (2.0, 1.0)],
        vec![(0.0, 0.0), (f64::NAN, 2.0)],
    ] {
        assert!(RatingCurve { points }.validate().is_err());
    }
}

/// Un charco quieto con una perturbación de celda por medio se calma: con un
/// paso mayor que el límite de estabilidad en dos dimensiones, crece.
#[test]
fn ripples_in_a_pond_die_out() {
    let g = Grid::rectangular(20, 20, 10.0, 0.01, |_, _| 0.0);
    let mut s = solver(&g, vec![], Equations::LocalInertial);
    let sign = |c: usize| {
        if (c % 20 + c / 20).is_multiple_of(2) {
            1.0
        } else {
            -1.0
        }
    };
    s.set_state(|c| [1.0 + 1e-3 * sign(c), 0.0, 0.0]);
    s.run_until(3600.0);
    let worst = (0..g.len())
        .map(|c| (s.depth(c) - 1.0).abs())
        .fold(0.0, f64::max);
    assert!(worst < 1e-4, "{worst}");
}
