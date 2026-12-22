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
