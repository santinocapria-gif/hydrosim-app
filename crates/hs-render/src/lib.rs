//! `hs-render`: visualización 3D técnica.
//!
//! Regla de arquitectura: este crate sólo **lee** datos (terreno, y en Fase 6
//! resultados). No depende de ningún solver y no modifica geometría.

pub mod camera;
pub mod colormap;
pub mod terrain_mesh;
pub mod terrain_renderer;

pub use camera::OrbitCamera;
pub use terrain_mesh::TerrainMesh;
pub use terrain_renderer::TerrainRenderer;
