//! Propiedades del esquema. Las soluciones exactas están en `hs-validation`.

mod common;

use common::*;
use hs_mesh::Grid;
use hs_surface::{Order, Params, Solver};

/// Lo mismo cuesta abajo en cada dirección: el esquema no distingue ejes.
#[test]
fn scheme_is_symmetric() {
    let run = |k: usize| {
        let f = move |x: f64, y: f64| {
            let (u, v) = match k {
                0 => (x, y),
                1 => (y, 20.0 - x),
                2 => (20.0 - x, 20.0 - y),
                _ => (20.0 - y, x),
            };
            (u, v)
        };
        let g = Grid::rectangular(20, 20, 1.0, 0.03, move |x, y| {
            let (u, v) = f(x, y);
            0.05 * u + 0.2 * (0.5 * v).sin()
        });
        let mut s = solver(&g, vec![], Order::Second);
        s.set_state(|c| {
            let [x, y] = g.center(c);
            let (u, v) = f(x, y);
            [if u > 12.0 && v < 9.0 { 0.8 } else { 0.0 }, 0.0, 0.0]
        });
        s.run_until(5.0);
        let mut out: Vec<(i64, i64, f64)> = (0..400)
            .map(|c| {
                let [x, y] = g.center(c);
                let (u, v) = f(x, y);
                (
                    (u * 2.0).round() as i64,
                    (v * 2.0).round() as i64,
                    s.depth(c),
                )
            })
            .collect();
        out.sort_by_key(|p| (p.0, p.1));
        out
    };
    let a = run(0);
    for k in 1..4 {
        for (p, q) in a.iter().zip(run(k)) {
            assert_eq!((p.0, p.1), (q.0, q.1));
            assert!((p.2 - q.2).abs() < 1e-12, "giro {k}: {} ≠ {}", p.2, q.2);
        }
    }
}

#[test]
fn rejects_bad_params() {
    let g = Grid::rectangular(3, 3, 1.0, 0.03, |_, _| 0.0);
    let p = Params {
        courant: 0.9,
        ..Params::default()
    };
    assert!(Solver::new(&g, p, vec![], vec![], None).is_err());
}
