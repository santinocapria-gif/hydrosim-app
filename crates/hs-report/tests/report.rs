//! El criterio de la fase: un informe reproducible de un escenario.

#[path = "../../hs-simulation/tests/common/mod.rs"]
mod common;

use common::{X0, Y0, project};
use hs_report::{Options, Section, pdf};
use hs_simulation::results::runs_dir;
use hs_simulation::{Job, Run, run};
use std::path::Path;

fn simulate(root: &Path, p: &hs_model::Project, id: uuid::Uuid, name: &str) -> Run {
    let out = runs_dir(root).join(name);
    let job = Job::new(root.into(), p, id).unwrap();
    run(&job, &out, |_, _| {}, |_| {}).unwrap();
    Run::open(&out).unwrap()
}

#[test]
fn the_same_run_gives_the_same_file() {
    let d = tempfile::tempdir().unwrap();
    let (mut p, id) = project(d.path());
    // Nombres que romperían una plantilla armada con texto.
    p.info.name = "Loteo #1 *norte* $x$ \"A\" <b>".into();
    p.materials[0].name = "Pavimento _viejo_ [2]".into();
    let a = simulate(d.path(), &p, id, "a");
    p.surface_models[0].cell_size = 4.0;
    let b = simulate(d.path(), &p, id, "b");
    let sections = [Section {
        name: "Salida & <este>".into(),
        points: vec![[X0 + 70.0, Y0], [X0 + 70.0, Y0 + 40.0]],
    }];
    let o = Options {
        wet: 0.01,
        sections: &sections,
        compare: Some(&b),
        notes: "Prueba con #let y */ sueltos.".into(),
    };
    let first = pdf(&a, &o).unwrap();
    assert!(first.starts_with(b"%PDF-"));
    assert!(first.len() > 50_000);
    assert!(first == pdf(&a, &o).unwrap(), "no es reproducible");
    if let Ok(dir) = std::env::var("HYDROSIM_KEEP") {
        std::fs::write(Path::new(&dir).join("informe.pdf"), &first).unwrap();
    }
    // Otras opciones, otro archivo; y sin nada opcional también sale.
    let plain = pdf(&a, &Options::default()).unwrap();
    assert!(first != plain);

    let bad = Options {
        wet: 0.5,
        ..Options::default()
    };
    assert!(pdf(&a, &bad).is_err());
}
