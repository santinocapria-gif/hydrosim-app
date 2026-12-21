//! Validación contra soluciones exactas de las ecuaciones de aguas someras.
//!
//! Recopilación de casos: Delestre et al. (2013), *SWASHES*, Int. J. Numer.
//! Meth. Fluids 72. Las tolerancias son las medidas con margen: fijan el
//! desempeño actual, no lo adornan.

mod common;

use common::*;
use hs_mesh::{Grid, Side};
use hs_surface::{Boundary, G, Order, Params, Solver, TimeSeries};

/// Lago en reposo con lecho irregular, isla, obstáculos y cotas altas.
#[test]
fn lake_at_rest_stays_at_rest() {
    for order in [Order::First, Order::Second] {
        let mut g = Grid::rectangular(40, 30, 2.0, 0.03, |x, y| {
            500.0 + (0.3 * x).sin() * (0.4 * y).cos() + if x > 60.0 { 1.4 } else { 0.0 }
        });
        for c in [405, 406, 445, 446] {
            g.active[c] = false;
        }
        let mut s = solver(&g, vec![], order);
        s.set_state(|c| [(500.6 - g.z[c]).max(0.0), 0.0, 0.0]);
        let v0 = s.storage();
        s.run_until(200.0);
        let speed = (0..g.len()).map(|c| s.speed(c)).fold(0.0, f64::max);
        assert!(speed < 1e-10, "{order:?}: velocidad espuria {speed:e}");
        for c in (0..g.len()).filter(|c| g.active[*c] && g.z[*c] < 500.6) {
            assert!((s.depth(c) + g.z[c] - 500.6).abs() < 1e-11);
        }
        assert!((s.storage() - v0).abs() < 1e-9);
    }
}

/// Rotura de presa sobre lecho seco (Ritter, 1892).
fn ritter(x: f64, t: f64, h0: f64, x0: f64) -> [f64; 2] {
    let c0 = (G * h0).sqrt();
    let xi = (x - x0) / t;
    if xi <= -c0 {
        [h0, 0.0]
    } else if xi < 2.0 * c0 {
        let h = (2.0 * c0 - xi).powi(2) / (9.0 * G);
        [h, 2.0 / 3.0 * (c0 + xi)]
    } else {
        [0.0, 0.0]
    }
}

#[test]
fn dam_break_on_dry_bed() {
    let mut e = Vec::new();
    for n in [200, 400, 800] {
        let g = Grid::rectangular(n, 1, 100.0 / n as f64, 0.0, |_, _| 0.0);
        let mut s = solver(&g, vec![], Order::Second);
        s.set_state(|c| [if g.center(c)[0] < 50.0 { 1.0 } else { 0.0 }, 0.0, 0.0]);
        s.run_until(6.0);
        e.push(l1_depth(&s, &g, |x| ritter(x, 6.0, 1.0, 50.0)[0]));
    }
    println!("Ritter L1(h): {e:?}");
    assert!(e[2] < 0.002);
    assert!(e[0] / e[1] > 1.6 && e[1] / e[2] > 1.6, "convergencia {e:?}");
}

/// Rotura de presa sobre lecho mojado (Stoker, 1957), con salto.
#[test]
fn dam_break_on_wet_bed() {
    let (hl, hr) = (1.0f64, 0.1f64);
    let (cl, cr) = ((G * hl).sqrt(), (G * hr).sqrt());
    // Velocidad del salto por bisección de las relaciones de salto.
    let state = |s: f64| {
        let hm = 0.5 * hr * ((1.0 + 8.0 * s * s / (cr * cr)).sqrt() - 1.0);
        let um = s * (1.0 - hr / hm);
        (hm, um, um + 2.0 * (G * hm).sqrt() - 2.0 * cl)
    };
    let (mut a, mut b) = (cr * 1.0001, 10.0 * cl);
    for _ in 0..200 {
        let m = 0.5 * (a + b);
        if state(m).2 > 0.0 { b = m } else { a = m }
    }
    let (shock, (hm, um, _)) = (a, state(a));
    let t = 6.0;
    let exact = |x: f64| {
        let xi = (x - 50.0) / t;
        if xi <= -cl {
            hl
        } else if xi < um - (G * hm).sqrt() {
            (2.0 * cl - xi).powi(2) / (9.0 * G)
        } else if xi < shock {
            hm
        } else {
            hr
        }
    };
    let mut e = Vec::new();
    for n in [200, 400, 800] {
        let g = Grid::rectangular(n, 1, 100.0 / n as f64, 0.0, |_, _| 0.0);
        let mut s = solver(&g, vec![], Order::Second);
        s.set_state(|c| [if g.center(c)[0] < 50.0 { hl } else { hr }, 0.0, 0.0]);
        s.run_until(t);
        e.push(l1_depth(&s, &g, exact));
    }
    println!("Stoker L1(h): {e:?}");
    assert!(e[2] < 0.001);
    assert!(e[0] / e[1] > 1.6 && e[1] / e[2] > 1.6, "convergencia {e:?}");
}

/// Superficie plana que rota en un paraboloide (Thacker, 1981): 2D con
/// frentes seco/mojado móviles.
#[test]
fn thacker_planar_surface() {
    let (a, h0, eta, l) = (1.0f64, 0.1f64, 0.5f64, 4.0f64);
    let w = (2.0 * G * h0).sqrt() / a;
    let bed = |x: f64, y: f64| {
        let r2 = (x - l / 2.0).powi(2) + (y - l / 2.0).powi(2);
        -h0 * (1.0 - r2 / (a * a))
    };
    let depth = |x: f64, y: f64, t: f64| {
        let (px, py) = (x - l / 2.0, y - l / 2.0);
        let surf = eta * h0 / (a * a) * (2.0 * px * (w * t).cos() + 2.0 * py * (w * t).sin() - eta);
        (surf - bed(x, y)).max(0.0)
    };
    let period = 2.0 * std::f64::consts::PI / w;
    let mut e = Vec::new();
    for n in [50, 100, 200] {
        let g = Grid::rectangular(n, n, l / n as f64, 0.0, bed);
        let mut s = solver(&g, vec![], Order::Second);
        s.set_state(|c| {
            let [x, y] = g.center(c);
            [depth(x, y, 0.0), 0.0, eta * w]
        });
        let v0 = s.storage();
        s.run_until(period);
        let err: f64 = (0..g.len())
            .map(|c| {
                let [x, y] = g.center(c);
                (s.depth(c) - depth(x, y, period)).abs()
            })
            .sum::<f64>()
            * g.cell_area()
            / v0;
        e.push(err);
        assert!((s.storage() - v0).abs() < 1e-12 * v0);
    }
    println!("Thacker L1 relativo tras un período: {e:?}");
    assert!(e[2] < 0.03);
    assert!(e[0] / e[1] > 1.6 && e[1] / e[2] > 1.6, "convergencia {e:?}");
}

/// Permanente con fricción de Manning (método de MacDonald et al., 1997): se
/// fija el perfil h(x) y se integra el lecho que lo hace solución exacta.
fn macdonald(
    n: usize,
    q: f64,
    manning: f64,
    h: impl Fn(f64) -> f64,
    supercritical: bool,
) -> (f64, f64) {
    let l = 1000.0;
    let slope = |x: f64| {
        let dh = (h(x + 1e-3) - h(x - 1e-3)) / 2e-3;
        (q * q / (G * h(x).powi(3)) - 1.0) * dh - (manning * q).powi(2) / h(x).powf(10.0 / 3.0)
    };
    // Lecho por Simpson, fino, desde aguas abajo.
    let m = 20_000;
    let d = l / m as f64;
    let mut z = vec![0.0; m + 1];
    for k in (0..m).rev() {
        let x = k as f64 * d;
        z[k] = z[k + 1] - d / 6.0 * (slope(x) + 4.0 * slope(x + d / 2.0) + slope(x + d));
    }
    let bed = |x: f64| {
        let p = (x / d).clamp(0.0, m as f64 - 1e-9);
        let k = p as usize;
        z[k] + (p - k as f64) * (z[k + 1] - z[k])
    };
    let mut g = Grid::rectangular(n, 1, l / n as f64, manning, |x, _| bed(x));
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 1);
    let w = g.dx; // ancho de la franja
    let out = if supercritical {
        Boundary::FreeFall
    } else {
        Boundary::Stage(TimeSeries::constant(h(l)))
    };
    let mut s = solver(
        &g,
        vec![Boundary::Discharge(TimeSeries::constant(q * w)), out],
        Order::Second,
    );
    s.set_state(|c| [h(g.center(c)[0]), 0.0, 0.0]);
    s.run_until(6000.0);
    let eh = l1_depth(&s, &g, &h) / (0..n).map(|c| h(g.center(c)[0])).sum::<f64>() * n as f64;
    let eq = (n / 10..n)
        .map(|c| (s.velocity(c)[0] * s.depth(c) - q).abs() / q)
        .fold(0.0, f64::max);
    (eh, eq)
}

#[test]
fn macdonald_subcritical() {
    let hc = (4.0f64 / G).powf(1.0 / 3.0);
    let h = |x: f64| hc * (1.0 + 0.5 * (-16.0 * (x / 1000.0 - 0.5f64).powi(2)).exp());
    let e: Vec<_> = [50, 100, 200]
        .iter()
        .map(|n| macdonald(*n, 2.0, 0.033, h, false))
        .collect();
    println!("MacDonald subcrítico (h, q): {e:?}");
    assert!(e[2].0 < 0.0003 && e[2].1 < 0.002);
    assert!(e[0].0 / e[1].0 > 2.0 && e[1].0 / e[2].0 > 2.0);
}

#[test]
fn macdonald_supercritical() {
    let hc = (2.5f64 * 2.5 / G).powf(1.0 / 3.0);
    let h = |x: f64| hc * (1.0 - 0.2 * (-36.0 * (x / 1000.0 - 0.5f64).powi(2)).exp());
    let e: Vec<_> = [50, 100, 200]
        .iter()
        .map(|n| macdonald(*n, 2.5, 0.04, h, true))
        .collect();
    println!("MacDonald supercrítico (h, q): {e:?}");
    assert!(e[2].0 < 0.005 && e[2].1 < 0.01);
}

/// Lámina delgada uniforme sobre un plano, con desnivel entre celdas mayor
/// que el tirante y Froude bajo: el régimen de lluvia sobre césped. Debe dar
/// el tirante normal de Manning.
#[test]
fn thin_film_reaches_normal_depth() {
    let (slope, manning, q) = (0.02, 0.15, 1.0e-3);
    let hn = (q * manning / f64::sqrt(slope)).powf(0.6);
    let mut g = Grid::rectangular(60, 1, 2.0, manning, |x, _| 10.0 - slope * x);
    assert!(slope * g.dx > 2.0 * hn);
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 1);
    let mut s = solver(
        &g,
        vec![
            Boundary::Discharge(TimeSeries::constant(q * g.dx)),
            Boundary::NormalDepth { slope },
        ],
        Order::Second,
    );
    s.run_until(7200.0);
    for c in 2..58 {
        let r = s.depth(c) / hn - 1.0;
        assert!(r.abs() < 0.005, "celda {c}: {:.3} %", r * 100.0);
    }
}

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
