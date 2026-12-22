//! Compila el motor SWMM vendorizado como biblioteca estática.
//!
//! - Sin `/fp:fast` (el CMake upstream lo usa en Release): priorizamos
//!   reproducibilidad numérica sobre velocidad.
//! - Sin OpenMP: SWMM corre en el proceso worker; el paralelismo lo maneja
//!   HYDROSIM a nivel de escenarios. (Reevaluar en Fase 9 con benchmarks.)

use std::path::PathBuf;

fn main() {
    // Al correr y no al compilar: el repositorio puede haberse movido.
    let here = std::env::var_os("CARGO_MANIFEST_DIR").expect("lo define cargo");
    let root = PathBuf::from(here).join("../../third_party/swmm-5.2.4");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("third_party/swmm-5.2.4 no encontrado")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "c"))
        .collect();
    files.sort();
    assert!(files.len() > 40, "fuente SWMM incompleta");

    let mut b = cc::Build::new();
    b.files(&files)
        .include(&root)
        .include(root.join("include"))
        .warnings(false);
    if b.get_compiler().is_like_msvc() {
        b.define("_CRT_SECURE_NO_WARNINGS", None);
    }
    b.compile("swmm5");

    println!("cargo:rerun-if-changed={}", root.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        println!("cargo:rustc-link-lib=m");
    }
}
