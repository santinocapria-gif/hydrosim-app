//! `hs-mesh`: malla hidráulica cartesiana uniforme (ADR-005).

mod build;
mod grid;

pub use build::{MAX_CELLS, MeshInput, MeshReport, build};
pub use grid::{BoundaryFace, Grid, Side};
