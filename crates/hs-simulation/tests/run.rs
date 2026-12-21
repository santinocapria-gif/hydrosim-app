//! De un proyecto a los resultados en disco.

use hs_gis::{Crs, GeoTransform, Raster, write_geotiff};
use hs_model::Project;
use hs_model::hydrology::{Hyetograph, InfiltrationModel, MM_H, Material, Storm};
use hs_model::surface::*;
use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
use hs_simulation::results::{Field, Run, SUMMARY_FILE, list_runs, runs_dir};
use hs_simulation::{Job, prepare, run};
use uuid::Uuid;

const X0: f64 = 5_640_000.0;
const Y0: f64 = 6_170_000.0;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
    Geometry::Polygon {
        exterior: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
            .iter()
            .map(|p| [X0 + p[0], Y0 + p[1], 0.0])
            .collect(),
        holes: vec![],
    }
}

/// Plano de 80 × 40 m con 1 % al este, un edificio, césped al sur, salida por
/// el este y una tormenta de 30 mm en 10 min.
fn project(root: &std::path::Path) -> (Project, Uuid) {
    let crs = Crs::from_epsg(5347).unwrap();
    let src = root.join("dem_origen.tif");
    let data = (0..80 * 40)
        .map(|k| 50.0 - 0.01 * ((k % 80) as f32 + 0.5))
        .collect();
    let geo = GeoTransform::north_up(X0, Y0 + 40.0, 1.0);
    write_geotiff(
        &src,
        &Raster::new(80, 40, geo, Some(crs.clone()), data).unwrap(),
    )
    .unwrap();
    let mut p = Project::new("Prueba");
    let (terrain, _) = hs_terrain::import_raster(root, &src, "DEM", None).unwrap();
    let mut v = VectorLayer::new("Plano", crs.label(), crs.wkt.clone());
    v.push(
        FeatureClass::Building,
        String::new(),
        rect(30.0, 15.0, 40.0, 25.0),
        false,
    );
    v.push(
        FeatureClass::Street,
        String::new(),
        rect(0.0, 0.0, 80.0, 10.0),
        false,
    );
    let east = Geometry::LineString(vec![[X0 + 80.0, Y0, 0.0], [X0 + 80.0, Y0 + 40.0, 0.0]]);
    let line = v.push(FeatureClass::Boundary, String::new(), east, false);
    let material = |name: &str, manning_n, infiltration| Material {
        id: Uuid::new_v4(),
        name: name.into(),
        manning_n,
        depression_m: 0.001,
        infiltration,
        source: "prueba".into(),
    };
    p.materials = vec![
        material("Pavimento", 0.015, InfiltrationModel::Impervious),
        material(
            "Césped",
            0.05,
            InfiltrationModel::Constant {
                rate_m_s: 20.0 * MM_H,
            },
        ),
    ];
    p.storms = vec![Storm {
        id: Uuid::new_v4(),
        name: "T".into(),
        hyetograph: Hyetograph::new(vec![0.0, 600.0], vec![180.0 * MM_H]).unwrap(),
        description: String::new(),
    }];
    let id = Uuid::new_v4();
    p.surface_models.push(SurfaceModel {
        id,
        name: "Base".into(),
        terrain: terrain.id,
        cell_size: 2.0,
        domain: None,
        building_layers: vec![v.id],
        default_material: p.materials[0].id,
        zones: vec![MaterialZone {
            layer: v.id,
            class: FeatureClass::Street,
            material: p.materials[1].id,
        }],
        boundaries: vec![BoundaryLine {
            name: "Salida".into(),
            line: FeatureRef {
                layer: v.id,
                feature: line,
            },
            condition: BoundaryCondition::FreeFall,
        }],
        perimeter: None,
        storm: Some(p.storms[0].id),
        duration_s: 1500.0,
        output_every_s: 300.0,
        network: None,
        network_step_s: None,
    });
    p.terrains.push(terrain);
    p.vectors.push(v);
    p.validate().unwrap();
    (p, id)
}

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
