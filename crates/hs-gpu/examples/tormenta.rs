//! Dónde se va el tiempo de una tormenta en la placa de video. Uso:
//! `cargo run --release -p hs-gpu --example tormenta [lado] [segundos] [cpu]`
//!
//! Mide el mismo terreno sin fuentes, con lluvia e infiltración, y con bocas de
//! una red de drenaje, que obligan a leer sus celdas en cada paso.

use hs_gpu::Device;
use hs_hydrology::storm::uniform;
use hs_mesh::Grid;
use hs_model::hydrology::{InfiltrationModel, MM_H};
use hs_surface::{Params, Solver, SurfaceMaterial};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |k: usize, d: f64| args.get(k).and_then(|a| a.parse().ok()).unwrap_or(d);
    let (n, seconds) = (number(0, 1066.0) as usize, number(1, 20.0));
    let on_cpu = args.iter().any(|a| a == "cpu");
    let g = Grid::rectangular(n, n, 0.5, 0.03, |x, y| {
        0.02 * x + 0.3 * (0.05 * x).sin() * (0.07 * y).cos()
    });
    let soil = SurfaceMaterial {
        infiltration: InfiltrationModel::GreenAmpt {
            suction_m: 0.1,
            ks_m_s: 5.0 * MM_H,
            deficit: 0.2,
        },
        depression_m: 0.001,
    };
    let bare = SurfaceMaterial {
        infiltration: InfiltrationModel::Impervious,
        depression_m: 0.0,
    };
    println!("{} celdas, {seconds} s simulados", g.len());
    for (name, material, inlets) in [
        ("sólo hidráulica", bare, 0),
        ("con lluvia e infiltración", soil, 0),
        ("con lluvia, infiltración y 40 bocas", soil, 40),
    ] {
        let rain = (material == soil).then(|| uniform(80.0, 120.0).expect("válida"));
        let mut s = Solver::new(&g, Params::default(), vec![], vec![material], rain)
            .expect("modelo válido");
        s.set_state(|_| [0.03, 0.0, 0.0]);
        if !on_cpu {
            Device::open()
                .and_then(|d| d.accelerate(&mut s))
                .expect("placa de video");
        }
        let cells: Vec<usize> = (0..inlets).map(|k| (k * 7919 + n) % g.len()).collect();
        s.watch(&cells);
        // El primer tramo incluye la compilación y el arranque del flujo.
        s.run_until(2.0);
        let (from, before) = (s.time(), s.diagnostics().steps);
        let clock = Instant::now();
        if inlets == 0 {
            s.run_until(from + seconds);
        } else {
            while s.time() < from + seconds {
                let dt = s.step(from + seconds - s.time());
                for c in &cells {
                    s.exchange(*c, -0.001 * dt);
                }
            }
            s.sync();
        }
        s.health().expect("sin errores");
        let wall = clock.elapsed().as_secs_f64();
        let steps = s.diagnostics().steps - before;
        println!(
            "{name}: {:.1} ms por segundo simulado, {steps} pasos, {:.2} ms por paso; error de volumen {:.0e}",
            1e3 * wall / seconds,
            1e3 * wall / steps as f64,
            s.ledger().relative_error(s.storage())
        );
    }
}
