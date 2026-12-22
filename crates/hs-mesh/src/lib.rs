//! `hs-mesh`: malla hidráulica cartesiana, uniforme o con bloques
//! anidados 2:1 (ADR-005).

mod blocks;
mod build;
mod grid;

pub use blocks::{BLOCK, Blocks, MAX_LEVEL, SIDE};
pub use build::{Coarsen, Crest, MAX_CELLS, MeshInput, MeshReport, build};
pub use grid::{BoundaryFace, Grid, Side};
