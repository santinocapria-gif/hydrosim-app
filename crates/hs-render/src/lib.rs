//! `hs-render`: visualización 3D técnica.
//!
//! Regla de arquitectura: este crate sólo **lee** datos (terreno, resultados,
//! geometría). No depende de ningún solver y no modifica nada.

pub mod camera;
pub mod colormap;
pub mod grid;
pub mod scene;
pub mod terrain_mesh;
mod tiles;

pub use camera::OrbitCamera;
pub use grid::{GridView, PARTICLES, State};
pub use scene::{Overlay, Rod, Scene, Style, Vertex, WaterColor};
pub use terrain_mesh::{LocalFrame, TerrainMesh};
