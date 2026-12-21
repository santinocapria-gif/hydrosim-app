//! De un proyecto a los resultados en disco.

mod common;

use common::project;
use hs_gis::Crs;
use hs_model::surface::SurfaceModel;
use hs_model::vector::Geometry;
use hs_simulation::results::{Field, Run, SUMMARY_FILE, list_runs, runs_dir};
use hs_simulation::{Job, prepare, run};

#[test]
fn runs_a_project_model_and_writes_consistent_results() {
    let d = tempfile::tempdir().unwrap();
    let (p, id) = project(d.path());
    let job = Job::new(d.path().into(), &p, id).unwrap();
    // El trabajo guardado alcanza para repetir la corrida.
    let text = serde_json::to_string(&job).unwrap();
    assert_eq!(serde_json::from_str::<Job>(&text).unwrap(), job);

    let out = runs_dir(d.path()).join("a");
    let (mut cells, mut last) = (0, 0.0);
    let s = run(&job, &out, |n, _| cells = n, |p| last = p.time_s).unwrap();
    // Edificio de 10 × 10 m: 5 columnas y 6 filas (las extremas, por mitades).
    assert_eq!((cells, last), (800 - 30, 1500.0));
    assert_eq!(s.times, [0.0, 300.0, 600.0, 900.0, 1200.0, 1500.0]);
    assert!(s.warnings.is_empty(), "{:?}", s.warnings);

    // Lluvia sobre toda el área, techos incluidos: 30 mm × 3200 m².
    let b = s.balance;
    assert!((b.rain - 96.0).abs() < 1e-9);
    assert!(b.relative_error.abs() < 1e-11);
    assert!(b.infiltration > 0.0 && b.outflow > 60.0);

    let runs = list_runs(d.path());
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].summary, s);
    // El volumen de los mapas es el del balance (f32).
    let r = runs[0].load(Field::Depth(5)).unwrap();
    assert_eq!((r.width, r.height), (40, 20));
    let v: f64 = r
        .data
        .iter()
        .filter(|v| !v.is_nan())
        .map(|v| *v as f64 * 4.0)
        .sum();
    assert!((v / b.storage - 1.0).abs() < 1e-5);
    let max = runs[0].load(Field::MaxDepth).unwrap();
    assert!((max.stats().max / s.max_depth - 1.0).abs() < 1e-6);
    assert!(runs[0].load(Field::VelocityEast(2)).unwrap().stats().mean > 0.0);

    // La integral del hidrograma de salida es el volumen que salió.
    let (head, cols) = runs[0].series().unwrap();
    assert!(head.last().unwrap().contains("Salida"));
    let (t, q) = (&cols[0], cols.last().unwrap());
    let mut sum = 0.0;
    let mut t0 = 0.0;
    for (t, q) in t.iter().zip(q) {
        sum += q * (t - t0);
        t0 = *t;
    }
    assert!((sum / b.outflow - 1.0).abs() < 1e-9);

    // Una corrida no se pisa.
    assert!(run(&job, &out, |_, _| {}, |_| {}).is_err());
}

#[test]
fn unfinished_runs_are_not_listed() {
    let d = tempfile::tempdir().unwrap();
    let (p, id) = project(d.path());
    let job = Job::new(d.path().into(), &p, id).unwrap();
    let out = runs_dir(d.path()).join("a");
    run(&job, &out, |_, _| {}, |_| {}).unwrap();
    std::fs::remove_file(out.join(SUMMARY_FILE)).unwrap();
    assert!(list_runs(d.path()).is_empty() && Run::open(&out).is_err());
}

/// Una capa en otro CRS se transforma: la malla resulta la misma.
#[test]
fn layers_in_another_crs_are_transformed() {
    let d = tempfile::tempdir().unwrap();
    let (mut p, id) = project(d.path());
    let a = prepare(&Job::new(d.path().into(), &p, id).unwrap()).unwrap();
    let (from, to) = (Crs::from_epsg(5347).unwrap(), Crs::from_epsg(5346).unwrap());
    let l = &mut p.vectors[0];
    for f in &mut l.features {
        let v = match &mut f.geometry {
            Geometry::Polygon { exterior, .. } => exterior,
            Geometry::LineString(v) => v,
            Geometry::Point(_) => unreachable!(),
        };
        for q in v {
            let (mut x, mut y) = ([q[0]], [q[1]]);
            hs_gis::crs::transform(&from, &to, &mut x, &mut y).unwrap();
            *q = [x[0], y[0], 0.0];
        }
    }
    (l.crs_wkt, l.crs_label) = (to.wkt.clone(), to.label());
    let b = prepare(&Job::new(d.path().into(), &p, id).unwrap()).unwrap();
    assert_eq!(a.report.blocked, b.report.blocked);
    assert_eq!(a.grid.material, b.grid.material);
    assert!(b.warnings.iter().any(|w| w.contains("transformó")));
}

#[test]
fn explains_what_is_missing() {
    let d = tempfile::tempdir().unwrap();
    let (p, id) = project(d.path());
    let error = |f: &dyn Fn(&mut SurfaceModel)| {
        let mut p = p.clone();
        f(&mut p.surface_models[0]);
        let job = Job::new(d.path().into(), &p, id).unwrap();
        prepare(&job).err().unwrap().to_string()
    };
    assert!(error(&|m| m.storm = None).contains("no tiene agua"));
    // El edificio (id 1) no toca el contorno.
    assert!(error(&|m| m.boundaries[0].line.feature = 1).contains("no toca el contorno"));
    assert!(error(&|m| m.boundaries[0].line.feature = 99).contains("ya no existe"));
}
