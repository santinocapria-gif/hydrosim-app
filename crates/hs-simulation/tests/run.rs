//! De un proyecto a los resultados en disco.

mod common;

use common::project;
use hs_gis::Crs;
use hs_model::surface::*;
use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
use hs_simulation::frames::{Frames, OUTSIDE, load_scene};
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

/// Lo que lee el visor coincide con los mapas, en curso y al terminar.
#[test]
fn frames_can_be_read_while_the_run_advances() {
    let d = tempfile::tempdir().unwrap();
    let (p, id) = project(d.path());
    let job = Job::new(d.path().into(), &p, id).unwrap();
    let out = runs_dir(d.path()).join("a");
    let mut seen = Vec::new();
    let s = run(
        &job,
        &out,
        |_, _| {
            // Fondo y trabajo ya están cuando la corrida se anuncia.
            let scene = load_scene(&out).unwrap();
            assert_eq!(scene.buildings.len(), 1);
        },
        |p| {
            let f = Frames::live(&out, job.surface_model().unwrap(), p.saved);
            if f.times.len() > seen.len() {
                let last = f.load(f.times.len() - 1).unwrap();
                seen.push((*f.times.last().unwrap(), last));
            }
        },
    )
    .unwrap();
    let r = Run::open(&out).unwrap();
    let f = r.frames();
    assert_eq!(f.times, s.times);
    assert_eq!(seen.len(), 6);
    for (k, (t, live)) in seen.iter().enumerate() {
        assert_eq!(*t, s.times[k]);
        assert_eq!(*live, f.load(k).unwrap());
    }

    let last = f.load(5).unwrap();
    let h = r.load(Field::Depth(5)).unwrap();
    let v = r.load(Field::VelocityNorth(5)).unwrap();
    assert_eq!((last.width, last.height), (h.width, h.height));
    for (k, c) in last.cells.iter().enumerate() {
        if h.data[k].is_nan() {
            assert_eq!(*c, OUTSIDE);
        } else {
            assert_eq!((c[0], c[2]), (h.data[k], v.data[k]));
        }
    }
    // Serie en un punto = lectura celda por celda.
    let (x, y) = h.geo.pixel_center(30.0, 10.0);
    let series = f.at([x, y]).unwrap().unwrap();
    assert_eq!(series.len(), 6);
    for (k, q) in series.iter().enumerate() {
        assert_eq!(*q, f.load(k).unwrap().cells[10 * h.width + 30]);
    }
    assert!(f.at([x + 1e4, y]).unwrap().is_none());
}

/// Las corridas de versiones anteriores no guardaban el fondo.
#[test]
fn rebuilds_the_bed_of_older_runs() {
    let d = tempfile::tempdir().unwrap();
    let (p, id) = project(d.path());
    let job = Job::new(d.path().into(), &p, id).unwrap();
    let out = runs_dir(d.path()).join("a");
    run(&job, &out, |_, _| {}, |_| {}).unwrap();
    let a = load_scene(&out).unwrap();
    std::fs::remove_file(out.join(Field::Bed.file())).unwrap();
    let b = load_scene(&out).unwrap();
    let storm = p.storms[0].hyetograph.clone();
    assert_eq!((a.rain, b.rain), (Some(storm.clone()), Some(storm)));
    assert_eq!((a.bed.width, a.bed.geo), (b.bed.width, b.bed.geo));
    for (a, b) in a.bed.data.iter().zip(&b.bed.data) {
        assert!(a == b || a.is_nan() && b.is_nan());
    }
}

/// Dominio poligonal más chico que el terreno, con caudal por un borde que no
/// toca el límite de la malla y salida por curva nivel–caudal.
#[test]
fn discharge_enters_a_polygon_domain() {
    let d = tempfile::tempdir().unwrap();
    let (mut p, id) = project(d.path());
    let v = &mut p.vectors[0];
    let domain = v.push(
        FeatureClass::Boundary,
        String::new(),
        common::rect(10.0, 6.0, 70.0, 34.0),
        false,
    );
    let mut side = |x: f64| {
        let line = Geometry::LineString(vec![
            [common::X0 + x, common::Y0 + 6.0, 0.0],
            [common::X0 + x, common::Y0 + 34.0, 0.0],
        ]);
        v.push(FeatureClass::Boundary, String::new(), line, false)
    };
    let (west, east) = (side(10.0), side(70.0));
    let layer = v.id;
    let at = |feature| FeatureRef { layer, feature };
    for equations in [Equations::Full, Equations::LocalInertial] {
        let m = &mut p.surface_models[0];
        m.equations = equations;
        m.storm = None;
        m.building_layers.clear();
        m.zones.clear();
        m.domain = Some(at(domain));
        m.boundaries = vec![
            BoundaryLine {
                name: "Entrada".into(),
                line: at(west),
                condition: BoundaryCondition::Discharge(TimeSeries::constant(2.0)),
            },
            BoundaryLine {
                name: "Salida".into(),
                line: at(east),
                condition: BoundaryCondition::Rating(RatingCurve {
                    points: vec![(49.3, 0.0), (50.3, 20.0)],
                }),
            },
        ];
        let job = Job::new(d.path().into(), &p, id).unwrap();
        let out = runs_dir(d.path()).join(format!("{equations:?}"));
        let s = run(&job, &out, |_, _| {}, |_| {}).unwrap();
        assert!((s.balance.inflow - 3000.0).abs() < 1e-6, "{:?}", s.balance);
        assert!(s.balance.outflow > 2500.0, "{:?}", s.balance);
        assert!(s.balance.relative_error.abs() < 1e-11);
        let approximate = s.warnings.iter().any(|w| w.contains("inercial"));
        assert_eq!(approximate, equations == Equations::LocalInertial);
    }
}

/// Las celdas grandes no cambian el agua que hay ni el tamaño de los mapas, y
/// las zonas de detalle quedan finas.
#[test]
fn larger_cells_where_detail_is_not_needed() {
    let d = tempfile::tempdir().unwrap();
    let (mut p, id) = project(d.path());
    p.surface_models[0].cell_size = 0.5;
    p.surface_models[0].duration_s = 300.0;
    let go = |p: &hs_model::Project, name: &str| {
        let job = Job::new(d.path().into(), p, id).unwrap();
        let out = runs_dir(d.path()).join(name);
        let s = run(&job, &out, |_, _| {}, |_| {}).unwrap();
        (s, Run::open(&out).unwrap())
    };
    let (fine, a) = go(&p, "fina");
    p.surface_models[0].coarsening = Some(Coarsening {
        levels: 3,
        relief_m: 0.01,
    });
    let (mixed, b) = go(&p, "mixta");
    assert!(mixed.active_cells < fine.active_cells);
    assert_eq!(mixed.uniform_cells, Some(fine.active_cells));
    assert_eq!((fine.domain_m2(), mixed.domain_m2()), (3100.0, 3100.0));
    assert!((mixed.balance.rain - fine.balance.rain).abs() < 1e-9);
    assert!(mixed.balance.relative_error.abs() < 1e-11);
    let ratio = mixed.balance.outflow / fine.balance.outflow;
    assert!((ratio - 1.0).abs() < 0.005, "{ratio}");
    let (x, y) = (
        a.load(Field::MaxDepth).unwrap(),
        b.load(Field::MaxDepth).unwrap(),
    );
    assert_eq!((x.width, x.height), (y.width, y.height));
    let mut worst = 0.0f32;
    for (x, y) in x.data.iter().zip(&y.data) {
        assert_eq!(x.is_nan(), y.is_nan());
        worst = worst.max((x - y).abs());
    }
    assert!(worst < 0.005, "{worst} m");

    // Una zona de detalle en una capa que el modelo no usa para otra cosa.
    let mut v = VectorLayer::new(
        "Detalle",
        p.vectors[0].crs_label.clone(),
        p.vectors[0].crs_wkt.clone(),
    );
    v.push(
        FeatureClass::Detail,
        String::new(),
        common::rect(50.0, 12.0, 74.0, 34.0),
        false,
    );
    p.vectors.push(v);
    let (detailed, _) = go(&p, "detalle");
    assert!(detailed.active_cells > mixed.active_cells);
    assert_eq!(detailed.uniform_cells, mixed.uniform_cells);

    // Si casi ninguna se agranda, la corrida puede tardar más: se avisa.
    let slow = |w: &[String]| w.iter().any(|w| w.contains("tardar más"));
    assert!(!slow(&mixed.warnings), "{:?}", mixed.warnings);
    p.surface_models[0].cell_size = 4.0;
    let (few, _) = go(&p, "pocas");
    assert!(slow(&few.warnings), "{:?}", few.warnings);

    p.surface_models[0].equations = Equations::LocalInertial;
    assert!(p.surface_models[0].validate().is_err());
}

/// Un muro dibujado como línea retiene el agua aunque sea más angosto que la
/// celda, también con celdas grandes alrededor.
#[test]
fn a_breakline_holds_water_back() {
    let d = tempfile::tempdir().unwrap();
    let (mut p, id) = project(d.path());
    p.surface_models[0].cell_size = 1.0;
    let (layer, crs) = (p.vectors[0].id, p.vectors[0].crs_wkt.clone());
    let line = Geometry::LineString(vec![
        [common::X0 + 60.4, common::Y0, 0.0],
        [common::X0 + 62.7, common::Y0 + 40.0, 0.0],
    ]);
    let mut v = VectorLayer::new("Muros", p.vectors[0].crs_label.clone(), crs);
    v.push(FeatureClass::Breakline, String::new(), line, false);
    let walls = v.id;
    p.vectors.push(v);
    let go = |p: &hs_model::Project, name: &str| {
        let job = Job::new(d.path().into(), p, id).unwrap();
        let out = runs_dir(d.path()).join(name);
        run(&job, &out, |_, _| {}, |_| {}).unwrap()
    };
    let open = go(&p, "sin");
    p.surface_models[0].crests = vec![CrestLines {
        layer: walls,
        height_m: Some(0.4),
    }];
    let held = go(&p, "con");
    // Lo que cae al oeste del muro no sale; el muro tiene 40 cm y no rebalsa.
    assert!(held.warnings.is_empty(), "{:?}", held.warnings);
    assert!(held.balance.outflow < 0.35 * open.balance.outflow);
    assert!(held.balance.relative_error.abs() < 1e-11);
    p.surface_models[0].coarsening = Some(Coarsening {
        levels: 1,
        relief_m: 0.05,
    });
    let mixed = go(&p, "mixta");
    assert!(mixed.active_cells < held.active_cells);
    let ratio = mixed.balance.outflow / held.balance.outflow;
    assert!((ratio - 1.0).abs() < 0.02, "{ratio}");

    // Sin altura hace falta la cota de la línea, y esta no la tiene.
    p.surface_models[0].crests[0].height_m = None;
    let job = Job::new(d.path().into(), &p, id).unwrap();
    let e = prepare(&job).err().unwrap().to_string();
    assert!(e.contains("sin cota"), "{e}");
    p.vectors[1].features[0].has_z = true;
    let job = Job::new(d.path().into(), &p, id).unwrap();
    let w = prepare(&job).unwrap().warnings;
    assert!(
        w.iter().any(|w| w.contains("por debajo del terreno")),
        "{w:?}"
    );
    // Una capa sin líneas de quiebre no agrega nada.
    p.surface_models[0].crests[0].layer = layer;
    let job = Job::new(d.path().into(), &p, id).unwrap();
    let w = prepare(&job).unwrap().warnings;
    assert!(w.iter().any(|w| w.contains("no tiene líneas")), "{w:?}");
}

#[test]
fn warns_when_a_street_is_only_a_few_cells_wide() {
    let d = tempfile::tempdir().unwrap();
    let (mut p, id) = project(d.path());
    p.surface_models[0].cell_size = 4.0;
    let job = Job::new(d.path().into(), &p, id).unwrap();
    let w = prepare(&job).unwrap().warnings;
    // 80 × 10 m: el doble del área sobre el perímetro.
    assert!(w.iter().any(|w| w.contains("mide 8.9 m")), "{w:?}");
}
