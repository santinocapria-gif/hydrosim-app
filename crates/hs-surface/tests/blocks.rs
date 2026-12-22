//! El esquema con celdas de distinto tamaño.

mod common;

use common::*;
use hs_hydrology::storm::uniform;
use hs_mesh::{Grid, Side};
use hs_model::hydrology::{InfiltrationModel, MM, MM_H};
use hs_surface::{Boundary, Equations, Order, Params, Solver, SurfaceMaterial, TimeSeries};

/// Sin límite de desnivel: el tamaño depende sólo de `fine`, por posición.
fn blocks(g: &Grid, levels: u8, fine: impl Fn(f64, f64) -> bool) -> Grid {
    let detail: Vec<bool> = (0..g.len())
        .map(|c| {
            let [x, y] = g.center(c);
            fine(x, y)
        })
        .collect();
    g.coarsen(levels, f64::INFINITY, &detail)
}

/// Celdas activas de cada tamaño, en celdas finas.
fn sizes(g: &Grid) -> [usize; 4] {
    let mut n = [0; 4];
    for c in (0..g.len()).filter(|c| g.active[*c]) {
        n[(g.size(c) / g.dx).log2() as usize] += 1;
    }
    n
}

fn everything_on(g: &Grid, order: Order) -> Solver {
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
    let q = TimeSeries::new(vec![(0.0, 0.0), (300.0, 2.0), (900.0, 0.0)]).unwrap();
    Solver::new(
        g,
        Params {
            order,
            ..Params::default()
        },
        vec![Boundary::Discharge(q), Boundary::FreeFall],
        mats,
        Some(uniform(40.0, 10.0).unwrap()),
    )
    .unwrap()
}

fn rough(nx: usize, ny: usize) -> Grid {
    let mut g = Grid::rectangular(nx, ny, 2.0, 0.05, |x, y| {
        100.0 - 0.02 * x + 0.3 * (0.05 * x).sin() * (0.07 * y).cos()
    });
    for j in 10..14 {
        for i in 20..23 {
            g.active[j * nx + i] = false;
        }
    }
    g
}

/// Con todos los bloques finos no cambia nada: ni el esquema, ni los bordes, ni
/// las fuentes, ni lo que se deja sin recorrer por estar seco.
#[test]
fn equal_blocks_give_the_uniform_result() {
    for order in [Order::First, Order::Second] {
        let mut g = rough(83, 61);
        for c in 0..g.len() {
            g.material[c] = u16::from(c % 3 == 0);
        }
        g.set_side(Side::West, 0);
        g.set_side(Side::East, 1);
        let b = blocks(&g, 0, |_, _| true);
        let mut s = [everything_on(&g, order), everything_on(&b, order)];
        // Primero sólo un charco sobre terreno seco; después llueve.
        for (s, g) in s.iter_mut().zip([&g, &b]) {
            s.set_state(|c| {
                let [x, y] = g.center(c);
                [
                    if (x - 60.0).hypot(y - 60.0) < 20.0 {
                        1.0
                    } else {
                        0.0
                    },
                    0.0,
                    0.0,
                ]
            });
        }
        let mut worst = [0.0f64; 2];
        for t in [5.0, 20.0, 900.0] {
            for s in &mut s {
                s.run_until(t);
            }
            for c in (0..g.len()).filter(|c| g.active[*c]) {
                let k = b.cell_at((c % g.nx) as i64, (c / g.nx) as i64).unwrap();
                worst[0] = worst[0].max((s[0].depth(c) - s[1].depth(k)).abs());
                worst[1] = worst[1].max((s[0].speed(c) - s[1].speed(k)).abs());
            }
        }
        println!("{order:?}: {worst:?}");
        assert!(worst[0] < 1e-9 && worst[1] < 1e-7, "{worst:?}");
        assert_eq!(s[0].diagnostics().steps, s[1].diagnostics().steps);
    }
}

/// Fondo irregular con islas y agua quieta: no se mueve en ningún cambio de
/// tamaño.
#[test]
fn a_lake_stays_at_rest_across_sizes() {
    for order in [Order::First, Order::Second] {
        let g = Grid::rectangular(384, 384, 1.0, 0.0, |x, y| {
            (0.11 * x).sin() + (0.13 * y).cos() + 0.4 * (0.9 * x + 0.5 * y).sin()
        });
        let g = blocks(&g, 3, |x, y| (x - 90.0).hypot(y - 120.0) < 15.0);
        assert!(sizes(&g).iter().all(|n| *n > 0), "{:?}", sizes(&g));
        let mut s = solver(&g, vec![], order);
        s.set_state(|c| [0.6 - g.z[c], 0.0, 0.0]);
        s.run_until(20.0);
        let fast = (0..g.len()).map(|c| s.speed(c)).fold(0.0, f64::max);
        println!("{order:?}: {fast:e} m/s");
        assert!(fast < 1e-10, "{fast:e}");
    }
}

/// Escurrimiento uniforme en diagonal sobre un plano: los cambios de tamaño no
/// lo desvían.
#[test]
fn uniform_flow_does_not_see_the_size_changes() {
    let (n, h) = (0.03, 0.5f64);
    let slope = [0.004f64, 0.003];
    let g = Grid::rectangular(384, 384, 1.0, n, |x, y| -slope[0] * x - slope[1] * y);
    let g = blocks(&g, 3, |x, y| (x - 200.0).hypot(y - 180.0) < 20.0);
    let mut s = solver(&g, vec![], Order::Second);
    let q = h.powf(2.0 / 3.0) * 0.005f64.sqrt() / n;
    s.set_state(|_| [h, q * 0.8, q * 0.6]);
    s.run_until(5.0);
    // Lejos del contorno, hasta donde no llega su perturbación.
    let reach = 80.0;
    let mut worst = [0.0f64; 2];
    let mut seen = [0; 4];
    for c in 0..g.len() {
        let [x, y] = g.center(c);
        if [x, y, 384.0 - x, 384.0 - y].iter().any(|d| *d < reach) {
            continue;
        }
        seen[(g.size(c)).log2() as usize] += 1;
        let [u, v] = s.velocity(c);
        worst[0] = worst[0].max((s.depth(c) - h).abs());
        worst[1] = worst[1].max((u - 0.8 * q).hypot(v - 0.6 * q));
    }
    println!("{seen:?} {worst:?}");
    assert!(seen[0] > 0 && seen[1] > 0 && seen[2] > 0, "{seen:?}");
    assert!(worst[0] < 1e-12 && worst[1] < 1e-12, "{worst:?}");
}

/// Lluvia, infiltración, entrada, salida y un obstáculo, con celdas de cuatro
/// tamaños: el volumen cierra hasta el redondeo.
#[test]
fn volume_is_conserved_across_sizes() {
    for order in [Order::First, Order::Second] {
        let mut g = rough(400, 384);
        for c in 0..g.len() {
            g.material[c] = u16::from(c / 400 >= 192);
        }
        g.set_side(Side::West, 0);
        g.set_side(Side::East, 1);
        let cells = g.active_cells();
        let g = blocks(&g, 3, |x, _| (200.0..210.0).contains(&x));
        assert!(sizes(&g).iter().all(|n| *n > 0), "{:?}", sizes(&g));
        let mut s = everything_on(&g, order);
        s.run_until(900.0);
        let e = s.ledger().relative_error(s.storage());
        println!(
            "{order:?}: {} de {cells} celdas, error {e:e}",
            g.active_cells()
        );
        assert!(e.abs() < 1e-11);
        assert!((0..g.len()).all(|c| s.depth(c) >= 0.0));
        assert!(s.boundary_volume(1)[1] > 0.0);
    }
}

/// Rotura de presa circular: con celdas finas sólo en el centro el resultado
/// ahí es casi el de la malla toda fina, y mucho mejor que con todas grandes.
#[test]
fn refining_part_of_the_domain_pays_off() {
    let run = |g: &Grid| {
        let mut s = solver(g, vec![], Order::Second);
        s.set_state(|c| {
            let [x, y] = g.center(c);
            let r = (x - 128.0).hypot(y - 128.0);
            [if r < 12.0 { 2.0 } else { 0.5 }, 0.0, 0.0]
        });
        s.run_until(20.0);
        s
    };
    let flat = |n: usize, dx| Grid::rectangular(n, n, dx, 0.02, |_, _| 0.0);
    let fine = flat(256, 1.0);
    let coarse = flat(64, 4.0);
    let mixed = blocks(&fine, 2, |x, y| (x - 128.0).hypot(y - 128.0) < 40.0);
    let exact = run(&fine);
    let error = |g: &Grid| {
        let s = run(g);
        let (mut sum, mut n) = (0.0, 0);
        for c in 0..fine.len() {
            let p = fine.center(c);
            if (p[0] - 128.0).hypot(p[1] - 128.0) < 35.0 {
                let k = g.cell_near(p, 0.0).unwrap();
                sum += (s.depth(k) - exact.depth(c)).powi(2);
                n += 1;
            }
        }
        (sum / f64::from(n)).sqrt()
    };
    let (a, b) = (error(&mixed), error(&coarse));
    println!(
        "{:?} de {}: {a:.2e} m; todas grandes {b:.2e} m",
        sizes(&mixed),
        fine.len()
    );
    assert!(mixed.active_cells() * 3 < fine.len());
    assert!(a < 0.15 * b, "{a} {b}");
}

#[test]
fn what_needs_equal_cells_is_refused() {
    let g = blocks(
        &Grid::rectangular(128, 128, 1.0, 0.03, |_, _| 0.0),
        2,
        |_, _| false,
    );
    let p = Params {
        equations: Equations::LocalInertial,
        ..Params::default()
    };
    assert!(Solver::new(&g, p, vec![], vec![impervious()], None).is_err());
    let mut s = solver(&g, vec![], Order::Second);
    assert!(s.accelerate(|_| unreachable!()).is_err());
    s.run_until(1.0);
}
