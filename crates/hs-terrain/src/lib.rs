//! `hs-terrain`: gestión del terreno dentro del proyecto.
//!
//! Principios (ver ARCHITECTURE §4):
//! - El archivo importado se copia **literalmente** al paquete y se marca de
//!   sólo lectura. Nunca se modifica.
//! - Toda capa derivada registra la operación y sus parámetros
//!   ([`hs_model::terrain::TerrainOperation`]) y apunta a su capa madre.
//! - Cada GeoTIFF de trabajo se verifica por SHA-256 al cargarse.

pub mod hydro;
pub mod points;
pub mod store;
pub mod tin;

pub use points::{TopoPoint, read_points};
pub use store::{derive_from_points, derive_reprojected, import_raster, load_raster};
