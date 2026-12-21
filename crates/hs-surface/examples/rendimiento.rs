//! Celdas·paso por segundo del solver. Uso:
//! `cargo run --release -p hs-surface --example rendimiento [lado] [segundos]`

use hs_mesh::Grid;
use hs_model::hydrology::InfiltrationModel;
use hs_surface::{Params, Solver, SurfaceMaterial};

fn main() {
    let arg = |k: usize, d: f64| {
        std::env::args()
            .nth(k)
            .and_then(|a| a.parse().ok())
            .unwrap_or(d)
    };
    let (n, limit) = (arg(1, 500.0) as usize, arg(2, 5.0));
    // Terreno ondulado, todo mojado: el caso más caro.
    let g = Grid::rectangular(n, n, 2.0, 0.03, |x, y| {
        0.005 * x + 0.3 * (0.05 * x).sin() * (0.07 * y).cos()
    });
    let dry = SurfaceMaterial {
        infiltration: InfiltrationModel::Impervious,
        depression_m: 0.0,
    };
    let mut s = Solver::new(&g, Params::default(), vec![], vec![dry], None).expect("malla válida");
    s.set_state(|_| [0.5, 0.0, 0.0]);
    let clock = std::time::Instant::now();
    while clock.elapsed().as_secs_f64() < limit {
        s.step(f64::INFINITY);
    }
    let steps = s.diagnostics().steps as f64;
    println!(
        "{n}×{n} celdas, {steps} pasos: {:.1} millones de celdas·paso/s",
        steps * (n * n) as f64 / clock.elapsed().as_secs_f64() / 1e6
    );
}
