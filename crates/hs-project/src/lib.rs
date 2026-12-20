//! `hs-project`: persistencia de proyectos.
//!
//! Formato: carpeta-paquete `Nombre.hsim/`
//! ```text
//! Nombre.hsim/
//!   project.sqlite      base principal (modelo, metadatos, schema_version)
//!   session.lock        presente mientras el proyecto está abierto
//!   recovery/autosave.sqlite   copia de autoguardado
//!   backups/            copias rotativas al guardar
//!   logs/               logs de sesión y simulación
//!   terrain/            rasters de terreno (copias de origen inmutables + GeoTIFF de trabajo)
//! ```
//! Garantías:
//! - Guardado atómico: una transacción SQLite (journal WAL) por guardado.
//! - Integridad: `PRAGMA integrity_check` al abrir.
//! - Versionado: tabla `meta.schema_version` + migraciones secuenciales.
//! - Recuperación: si existe `session.lock` al abrir, la sesión anterior no se
//!   cerró limpiamente; si existe autoguardado (se borra al guardar/cerrar), se ofrece.

mod schema;
mod store;

pub use schema::SCHEMA_VERSION;
pub use store::{MAX_BACKUPS, OpenOutcome, ProjectStore, TERRAIN_DIR};

/// Extensión de la carpeta-paquete.
pub const PACKAGE_EXT: &str = "hsim";
