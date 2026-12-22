//! Declaraciones FFI de `swmm5.h` (SWMM 5.2.4). Usar `hs-network` en su lugar.
//!
//! `extern "system"` = `__stdcall` en Windows x86 y convención C en x64/Linux,
//! que coincide con `DLLEXPORT` de `swmm5.h`.
#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_double, c_float, c_int};

// swmm_Object
pub const SWMM_GAGE: c_int = 0;
pub const SWMM_SUBCATCH: c_int = 1;
pub const SWMM_NODE: c_int = 2;
pub const SWMM_LINK: c_int = 3;
pub const SWMM_SYSTEM: c_int = 100;

// swmm_GageProperty
pub const SWMM_GAGE_RAINFALL: c_int = 100;
// swmm_SubcatchProperty
pub const SWMM_SUBCATCH_AREA: c_int = 200;
pub const SWMM_SUBCATCH_RAINFALL: c_int = 202;
pub const SWMM_SUBCATCH_INFIL: c_int = 204;
pub const SWMM_SUBCATCH_RUNOFF: c_int = 205;
// swmm_NodeProperty
pub const SWMM_NODE_TYPE: c_int = 300;
pub const SWMM_NODE_ELEV: c_int = 301;
pub const SWMM_NODE_MAXDEPTH: c_int = 302;
pub const SWMM_NODE_DEPTH: c_int = 303;
pub const SWMM_NODE_HEAD: c_int = 304;
pub const SWMM_NODE_VOLUME: c_int = 305;
pub const SWMM_NODE_LATFLOW: c_int = 306;
pub const SWMM_NODE_INFLOW: c_int = 307;
pub const SWMM_NODE_OVERFLOW: c_int = 308;
// swmm_LinkProperty
pub const SWMM_LINK_TYPE: c_int = 400;
pub const SWMM_LINK_NODE1: c_int = 401;
pub const SWMM_LINK_NODE2: c_int = 402;
pub const SWMM_LINK_LENGTH: c_int = 403;
pub const SWMM_LINK_SLOPE: c_int = 404;
pub const SWMM_LINK_FULLDEPTH: c_int = 405;
pub const SWMM_LINK_FULLFLOW: c_int = 406;
pub const SWMM_LINK_SETTING: c_int = 407;
pub const SWMM_LINK_FLOW: c_int = 410;
pub const SWMM_LINK_DEPTH: c_int = 411;
pub const SWMM_LINK_VELOCITY: c_int = 412;
// swmm_SystemProperty
pub const SWMM_STARTDATE: c_int = 0;
pub const SWMM_CURRENTDATE: c_int = 1;
pub const SWMM_ELAPSEDTIME: c_int = 2;
pub const SWMM_ROUTESTEP: c_int = 3;
pub const SWMM_REPORTSTEP: c_int = 5;
pub const SWMM_TOTALSTEPS: c_int = 6;
pub const SWMM_FLOWUNITS: c_int = 8;
// swmm_FlowUnitsProperty
pub const SWMM_CMS: c_int = 3;
pub const SWMM_LPS: c_int = 4;

unsafe extern "system" {
    pub fn swmm_run(f1: *const c_char, f2: *const c_char, f3: *const c_char) -> c_int;
    pub fn swmm_open(f1: *const c_char, f2: *const c_char, f3: *const c_char) -> c_int;
    pub fn swmm_start(save_flag: c_int) -> c_int;
    pub fn swmm_step(elapsed_time: *mut c_double) -> c_int;
    pub fn swmm_end() -> c_int;
    pub fn swmm_report() -> c_int;
    pub fn swmm_close() -> c_int;
    pub fn swmm_getMassBalErr(
        runoff: *mut c_float,
        flow: *mut c_float,
        qual: *mut c_float,
    ) -> c_int;
    pub fn swmm_getVersion() -> c_int;
    pub fn swmm_getError(msg: *mut c_char, len: c_int) -> c_int;
    pub fn swmm_getWarnings() -> c_int;
    pub fn swmm_getCount(obj_type: c_int) -> c_int;
    pub fn swmm_getName(obj_type: c_int, index: c_int, name: *mut c_char, size: c_int);
    pub fn swmm_getIndex(obj_type: c_int, name: *const c_char) -> c_int;
    pub fn swmm_getValue(property: c_int, index: c_int) -> c_double;
    pub fn swmm_setValue(property: c_int, index: c_int, value: c_double);
}

unsafe extern "C" {
    /// Función interna de `massbal.c` (no está en la API pública): volumen
    /// guardado en nodos y enlaces, en ft³. Con 0 no modifica el estado.
    pub fn massbal_getStorage(is_final_storage: c_char) -> c_double;
}

/// Factor ft³ → m³ con el que el motor convierte caudales y volúmenes
/// (`swmm5.c`: `Ucf[VOLUME]`, `Qcf[CMS]`).
pub const M3_PER_FT3: f64 = 0.02832;

/// Hace que `fopen` de SWMM lea las rutas como UTF-8. En Windows el CRT usa por
/// defecto la página ANSI y falla con carpetas como `C:\Users\José`. Sólo cambia
/// la categoría de caracteres: el separador decimal sigue siendo el punto.
#[cfg(windows)]
pub fn use_utf8_paths() {
    use std::os::raw::{c_char, c_int};
    const LC_CTYPE: c_int = 2;
    unsafe extern "C" {
        fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    }
    // SAFETY: función del CRT con una cadena C constante.
    unsafe { setlocale(LC_CTYPE, c".UTF8".as_ptr()) };
}

#[cfg(not(windows))]
pub fn use_utf8_paths() {}

#[cfg(test)]
mod tests {
    #[test]
    fn links_and_reports_version_52x() {
        let v = unsafe { super::swmm_getVersion() };
        assert!((52000..53000).contains(&v), "versión SWMM inesperada: {v}");
    }
}
