//! El programa de línea de comandos, de punta a punta.

#[path = "../../../crates/hs-simulation/tests/common/mod.rs"]
mod common;

use common::{X0, Y0, project};
use hs_model::vector::{FeatureClass, Geometry};
use hs_project::ProjectStore;
use std::path::Path;
use std::process::Command;

fn hydrosim(args: &[&Path]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_hydrosim"))
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr);
    (o.status.success(), text.into_owned())
}

fn ok(args: &[&Path]) -> String {
    let (good, text) = hydrosim(args);
    assert!(good, "{args:?}\n{text}");
    text
}

#[test]
fn from_project_to_report() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("p.hsim");
    let store = ProjectStore::create(&root, &hs_model::Project::new("vacío")).unwrap();
    let (mut p, _) = project(&root);
    let cut = Geometry::LineString(vec![[X0 + 70.0, Y0, 0.0], [X0 + 70.0, Y0 + 40.0, 0.0]]);
    p.vectors[0].push(FeatureClass::Section, String::new(), cut, false);
    let mut store = store;
    store.save(&p).unwrap();

    // Con el proyecto abierto se puede leer y correr, pero no modificar.
    let arg = Path::new;
    assert!(ok(&[arg("info"), &root]).contains("Modelo 2D:   Base"));
    ok(&[arg("surface"), &root]);
    let dem = root.join("dem_origen.tif");
    let (good, text) = hydrosim(&[arg("terrain-import"), &root, &dem]);
    assert!(!good && text.contains("abierto en otra sesión"), "{text}");
    store.close().unwrap();
    ok(&[arg("terrain-import"), &root, &dem]);
    // Un error no deja el proyecto tomado.
    let (good, _) = hydrosim(&[arg("terrain-import"), &root, arg("no-existe.tif")]);
    assert!(!good);
    ok(&[arg("terrain-import"), &root, &dem]);

    let runs = ok(&[arg("runs"), &root]);
    let run = Path::new(runs.split(" — ").next().unwrap());
    let pdf = d.path().join("informe.pdf");
    ok(&[arg("report"), run, &pdf, arg("--compare"), run]);
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
    let csv = d.path().join("tablas");
    assert!(ok(&[arg("export-csv"), run, &csv]).contains("seccion_01_perfil_maximo.csv"));
    let map = d.path().join("dif.tif");
    ok(&[arg("compare"), run, run, arg("--map"), &map]);
    assert!(map.exists());
    let frames = d.path().join("cuadros");
    ok(&[arg("video"), run, &frames, arg("--wet"), arg("0.01")]);
    assert_eq!(std::fs::read_dir(&frames).unwrap().count(), 6);
    if let Ok(dir) = std::env::var("HYDROSIM_KEEP") {
        std::fs::copy(
            frames.join("cuadro_00002.png"),
            Path::new(&dir).join("cuadro.png"),
        )
        .unwrap();
        std::fs::copy(&pdf, Path::new(&dir).join("cli.pdf")).unwrap();
    }
}
