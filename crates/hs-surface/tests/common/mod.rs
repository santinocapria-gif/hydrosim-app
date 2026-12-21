#![allow(dead_code)]
use hs_mesh::Grid;
use hs_model::hydrology::InfiltrationModel;
use hs_surface::{Boundary, Order, Params, Solver, SurfaceMaterial};

pub fn solver(g: &Grid, b: Vec<Boundary>, order: Order) -> Solver {
    let p = Params {
        order,
        ..Params::default()
    };
    Solver::new(g, p, b, vec![impervious()], None).unwrap()
}

pub fn impervious() -> SurfaceMaterial {
    SurfaceMaterial {
        infiltration: InfiltrationModel::Impervious,
        depression_m: 0.0,
    }
}

/// Error medio absoluto de tirante sobre la primera fila.
pub fn l1_depth(s: &Solver, g: &Grid, exact: impl Fn(f64) -> f64) -> f64 {
    (0..g.nx)
        .map(|c| (s.depth(c) - exact(g.center(c)[0])).abs())
        .sum::<f64>()
        / g.nx as f64
}
