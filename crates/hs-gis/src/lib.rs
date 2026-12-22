//! `hs-gis`: sistemas de referencia, lectura/escritura de rasters y reproyección.
//!
//! GDAL y PROJ se compilan desde fuente (crates `gdal-src`, `proj-sys`) y se
//! enlazan estáticamente. PROJ necesita su base `proj.db` en tiempo de
//! ejecución: ver [`init`].

pub mod crs;
pub mod raster;
pub mod reproject;

pub use crs::{ARGENTINA_CRS, Crs, CrsKind};
pub use raster::{
    GeoTransform, Raster, RasterWarning, hillshade, probe_raster, read_raster, read_value,
    write_geotiff,
};
pub use reproject::reproject;

use std::sync::OnceLock;

static INIT: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();

/// Configura la ubicación de `proj.db`. Idempotente.
///
/// Orden de búsqueda:
/// 1. Variable de entorno `HYDROSIM_PROJ_DATA`.
/// 2. Carpeta `proj/` junto al ejecutable (instalación).
/// 3. Ruta compilada por defecto de PROJ (desarrollo con `cargo`).
///
/// Devuelve la carpeta configurada, o `None` si se usa la ruta por defecto.
pub fn init() -> Option<std::path::PathBuf> {
    INIT.get_or_init(|| {
        let candidates = [
            std::env::var_os("HYDROSIM_PROJ_DATA").map(std::path::PathBuf::from),
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("proj"))),
        ];
        for dir in candidates.into_iter().flatten() {
            if dir.join("proj.db").is_file() {
                set_proj_search_path(&dir);
                tracing::info!(path = %dir.display(), "PROJ: usando proj.db");
                return Some(dir);
            }
        }
        tracing::info!("PROJ: usando ruta compilada por defecto");
        None
    })
    .clone()
}

fn set_proj_search_path(dir: &std::path::Path) {
    let Some(s) = dir.to_str().and_then(|s| std::ffi::CString::new(s).ok()) else {
        tracing::warn!(path = %dir.display(), "ruta de PROJ no representable");
        return;
    };
    let paths = [s.as_ptr(), std::ptr::null()];
    // SAFETY: arreglo terminado en nulo de cadenas C válidas durante la llamada;
    // OSRSetPROJSearchPaths copia las cadenas.
    unsafe { gdal_sys::OSRSetPROJSearchPaths(paths.as_ptr()) };
}

/// Versión de GDAL y PROJ enlazadas (para el informe de diagnóstico).
pub fn versions() -> String {
    let b = gdal::version::VersionInfo::build_info();
    format!(
        "GDAL {} · PROJ {}",
        gdal::version::VersionInfo::release_name(),
        b.get("PROJ_RUNTIME_VERSION")
            .map(String::as_str)
            .unwrap_or("?")
    )
}

pub(crate) fn gerr(e: gdal::errors::GdalError) -> hs_core::HsError {
    hs_core::HsError::InvalidInput(format!("GDAL: {e}"))
}
