use hs_core::HsError;
use hs_model::{Project, Scenario};
use hs_project::ProjectStore;

fn pkg(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("Prueba.hsim")
}

#[test]
fn save_open_roundtrip_is_identical() {
    let d = tempfile::tempdir().unwrap();
    let mut p = Project::new("Barrio Sur");
    p.info.description = "Cuenca urbana — ñandú, cotas IGN".into();
    p.info.crs = Some("EPSG:5347".into());
    p.scenarios.push(Scenario::new("Sumideros obstruidos 50%"));
    let mut s = ProjectStore::create(&pkg(&d), &p).unwrap();
    p.info.author = "S.".into();
    s.save(&p).unwrap();
    s.close().unwrap();

    let o = ProjectStore::open(&pkg(&d)).unwrap();
    assert_eq!(o.project, p);
    assert!(!o.unclean_shutdown);
    assert!(!o.recovery_available);
    o.store.close().unwrap();
}

#[test]
fn detects_unclean_shutdown_and_recovers_autosave() {
    let d = tempfile::tempdir().unwrap();
    let mut p = Project::new("P");
    let s = ProjectStore::create(&pkg(&d), &p).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    p.scenarios.push(Scenario::new("Cambio no guardado"));
    s.autosave(&p).unwrap();
    drop(s); // simula cierre inesperado: no se llama close()

    let o = ProjectStore::open(&pkg(&d)).unwrap();
    assert!(o.unclean_shutdown);
    assert!(o.recovery_available);
    assert_eq!(o.project.scenarios.len(), 1, "la base principal no cambia");
    let rec = o.store.load_recovery().unwrap();
    assert_eq!(rec, p);
    // Si se cierra sin decidir, se vuelve a ofrecer.
    o.store.release().unwrap();
    let o = ProjectStore::open(&pkg(&d)).unwrap();
    assert!(!o.unclean_shutdown && o.recovery_available);
    o.store.close().unwrap();
}

#[test]
fn backups_rotate() {
    let d = tempfile::tempdir().unwrap();
    let p = Project::new("P");
    let mut s = ProjectStore::create(&pkg(&d), &p).unwrap();
    for _ in 0..(hs_project::MAX_BACKUPS + 3) {
        s.save(&p).unwrap();
    }
    let n = std::fs::read_dir(pkg(&d).join("backups")).unwrap().count();
    assert_eq!(n, hs_project::MAX_BACKUPS);
    assert!(s.operation_log(100).unwrap().len() >= hs_project::MAX_BACKUPS + 4);
    s.close().unwrap();
}

#[test]
fn duplicate_gets_new_identity() {
    let d = tempfile::tempdir().unwrap();
    let mut p = Project::new("Original");
    let s = ProjectStore::create(&pkg(&d), &p).unwrap();
    let source = s.terrain_dir().join("source").join("abc");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("dem.tif"), b"cotas").unwrap();
    // Va lo que hay en pantalla, no lo último guardado.
    p.info.description = "sin guardar".into();
    let dest = d.path().join("Copia.hsim");
    s.duplicate_to(&p, &dest, "Copia").unwrap();
    s.close().unwrap();
    let copied = std::fs::read(dest.join("terrain/source/abc/dem.tif")).unwrap();
    assert_eq!(copied, b"cotas");
    let o = ProjectStore::open(&dest).unwrap();
    assert_eq!(o.project.info.name, "Copia");
    assert_ne!(o.project.info.id, p.info.id);
    assert_eq!(o.project.scenarios, p.scenarios);
    assert_eq!(o.project.info.description, "sin guardar");
    o.store.close().unwrap();
}

#[test]
fn rejects_corrupt_file() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(pkg(&d)).unwrap();
    std::fs::write(pkg(&d).join("project.sqlite"), b"esto no es sqlite").unwrap();
    assert!(matches!(
        ProjectStore::open(&pkg(&d)),
        Err(HsError::CorruptProject(_))
    ));
}

#[test]
fn refuses_non_empty_target() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(pkg(&d)).unwrap();
    std::fs::write(pkg(&d).join("x.txt"), b"x").unwrap();
    assert!(ProjectStore::create(&pkg(&d), &Project::new("P")).is_err());
}

#[test]
fn terrain_metadata_roundtrip() {
    use hs_model::terrain::{TerrainLayer, TerrainOperation};
    let d = tempfile::tempdir().unwrap();
    let mut p = Project::new("T");
    let base = TerrainLayer {
        id: uuid::Uuid::new_v4(),
        name: "MDT".into(),
        derived_from: None,
        source_path: "C:/datos/mdt.tif".into(),
        source_copy: Some("terrain/source/x/mdt.tif".into()),
        raster_file: "terrain/x.tif".into(),
        sha256: "ab".repeat(32),
        crs_wkt: Some("WKT".into()),
        crs_label: "EPSG:5347 — POSGAR 2007 / Argentina 5".into(),
        crs_assigned_by_user: false,
        width: 10,
        height: 20,
        geo_transform: [0.0, 1.0, 0.0, 20.0, 0.0, -1.0],
        z_min: 1.0,
        z_max: 2.0,
        nodata_cells: 3,
        created_utc: chrono::Utc::now(),
        operations: vec![],
        warnings: vec!["w".into()],
    };
    let mut child = base.clone();
    child.id = uuid::Uuid::new_v4();
    child.derived_from = Some(base.id);
    child.operations = vec![TerrainOperation::Reproject {
        target_crs_label: "EPSG:5348".into(),
        target_crs_wkt: "WKT2".into(),
        cell_size: 1.0,
    }];
    p.terrains = vec![base, child];
    let mut s = ProjectStore::create(&pkg(&d), &p).unwrap();
    s.save(&p).unwrap();
    s.close().unwrap();
    let o = ProjectStore::open(&pkg(&d)).unwrap();
    assert_eq!(o.project, p);
    o.store.close().unwrap();
}

#[test]
fn vector_layers_roundtrip() {
    use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
    let d = tempfile::tempdir().unwrap();
    let mut p = Project::new("V");
    let mut v = VectorLayer::new("Catastro", "EPSG:5347".into(), "WKT".into());
    v.push(
        FeatureClass::Building,
        "EDIFICIOS".into(),
        Geometry::Polygon {
            exterior: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 5.0, 0.0]],
            holes: vec![],
        },
        false,
    );
    v.push(
        FeatureClass::Breakline,
        "CORDON".into(),
        Geometry::LineString(vec![[0.0, 0.0, 1.5], [3.0, 4.0, 1.6]]),
        true,
    );
    v.import_report.push("2 entidades convertidas".into());
    p.vectors.push(v);
    p.validate().unwrap();
    let mut s = ProjectStore::create(&pkg(&d), &p).unwrap();
    s.save(&p).unwrap();
    s.close().unwrap();
    let o = ProjectStore::open(&pkg(&d)).unwrap();
    assert_eq!(o.project, p);
    o.store.close().unwrap();
}

fn hydrology_project() -> Project {
    use hs_model::hydrology::*;
    let mut p = Project::new("H");
    let m = Material {
        id: uuid::Uuid::new_v4(),
        name: "Césped".into(),
        manning_n: 0.03,
        depression_m: 0.004,
        infiltration: InfiltrationModel::Horton {
            f0_m_s: 50.0 * MM_H,
            fmin_m_s: 5.0 * MM_H,
            decay_1_s: 1e-3,
            dry_time_s: 604_800.0,
            max_total_m: None,
        },
        source: "ensayo de campo".into(),
    };
    p.subcatchments.push(Subcatchment {
        id: uuid::Uuid::new_v4(),
        name: "S1".into(),
        area_m2: 1234.5,
        cover: vec![Cover {
            material: m.id,
            fraction: 1.0,
        }],
        origin: "ingresada".into(),
    });
    p.materials.push(m);
    p.storms.push(Storm {
        id: uuid::Uuid::new_v4(),
        name: "T5".into(),
        hyetograph: Hyetograph::new(vec![0.0, 300.0, 600.0], vec![1e-5, 2e-5]).unwrap(),
        description: "uniforme".into(),
    });
    p
}

#[test]
fn hydrology_roundtrip() {
    let d = tempfile::tempdir().unwrap();
    let p = hydrology_project();
    let mut s = ProjectStore::create(&pkg(&d), &p).unwrap();
    s.save(&p).unwrap();
    s.close().unwrap();
    let o = ProjectStore::open(&pkg(&d)).unwrap();
    assert_eq!(o.project, p);
    o.store.close().unwrap();
}

#[test]
fn rejects_subcatchment_with_unknown_material() {
    let mut p = hydrology_project();
    p.validate().unwrap();
    p.materials.clear();
    let e = p.validate().unwrap_err().to_string();
    assert!(e.contains("S1") && e.contains("material"), "{e}");
}

#[test]
fn rejects_invalid_or_duplicate_hydrology_items() {
    let mut p = hydrology_project();
    p.materials[0].manning_n = 0.0;
    assert!(p.validate().is_err());
    let mut p = hydrology_project();
    p.storms.push(p.storms[0].clone());
    assert!(p.validate().is_err());
    let mut p = hydrology_project();
    p.subcatchments[0].cover[0].fraction = 0.5;
    assert!(p.validate().is_err());
}

fn surface_project() -> Project {
    use hs_model::network::*;
    use hs_model::surface::*;
    use hs_model::terrain::TerrainLayer;
    let mut p = hydrology_project();
    let terrain = TerrainLayer {
        id: uuid::Uuid::new_v4(),
        name: "DEM".into(),
        derived_from: None,
        source_path: String::new(),
        source_copy: None,
        raster_file: String::new(),
        sha256: String::new(),
        crs_wkt: None,
        crs_label: String::new(),
        crs_assigned_by_user: false,
        width: 1,
        height: 1,
        geo_transform: [0.0, 1.0, 0.0, 0.0, 0.0, -1.0],
        z_min: 0.0,
        z_max: 0.0,
        nodata_cells: 0,
        created_utc: Default::default(),
        operations: vec![],
        warnings: vec![],
    };
    let line = FeatureRef {
        layer: uuid::Uuid::new_v4(),
        feature: 7,
    };
    p.surface_models.push(SurfaceModel {
        id: uuid::Uuid::new_v4(),
        name: "Base".into(),
        terrain: terrain.id,
        // Sin representación exacta: el archivo no debe cambiarlos.
        cell_size: 0.1 + 0.2,
        domain: Some(line),
        building_layers: vec![line.layer],
        default_material: p.materials[0].id,
        zones: vec![],
        boundaries: vec![BoundaryLine {
            name: "Arroyo".into(),
            line,
            condition: BoundaryCondition::Discharge(
                TimeSeries::new(vec![(0.0, 0.0), (1234.5678901234567, 1.0 / 3.0)]).unwrap(),
            ),
        }],
        perimeter: Some(BoundaryCondition::NormalDepth { slope: 0.005 }),
        storm: Some(p.storms[0].id),
        duration_s: 3600.0,
        output_every_s: 300.0,
        network: None,
        network_step_s: None,
        equations: Equations::LocalInertial,
        coarsening: None,
        crests: vec![],
    });
    p.terrains.push(terrain);
    let mut n = Network::new("Pluvial", "EPSG:5347".into(), "wkt".into());
    let (a, b, c, s) = (n.new_id(), n.new_id(), n.new_id(), n.new_id());
    let node = |id, name: &str, invert, kind| Node {
        id,
        name: name.into(),
        position: [0.1 + 0.2, 1.0 / 3.0],
        invert,
        initial_depth: 0.0,
        inflow: Some(TimeSeries::constant(0.1)),
        kind,
    };
    n.nodes = vec![
        node(
            a,
            "C1",
            9.0,
            NodeKind::Chamber {
                rim: 11.0,
                area: 1.13,
                cover: Cover::Lid { diameter: 0.6 },
            },
        ),
        node(
            b,
            "D1",
            8.0,
            NodeKind::Outfall {
                tailwater: Tailwater::Fixed(8.5),
                flap: true,
            },
        ),
    ];
    n.links = vec![Link {
        id: c,
        name: "T1".into(),
        from: a,
        to: b,
        kind: LinkKind::Conduit(Conduit::default()),
    }];
    n.inlets = vec![Inlet {
        id: s,
        name: "S1".into(),
        position: [1.0, 2.0],
        node: a,
        kind: InletKind::Curb {
            length: 1.0,
            height: 0.15,
        },
        clogging: 0.5,
    }];
    p.surface_models[0].network = Some(n.id);
    p.networks.push(n);
    p
}

#[test]
fn surface_model_roundtrip_is_exact() {
    let d = tempfile::tempdir().unwrap();
    let p = surface_project();
    ProjectStore::create(&pkg(&d), &p).unwrap().close().unwrap();
    let o = ProjectStore::open(&pkg(&d)).unwrap();
    assert_eq!(o.project, p);
    o.store.close().unwrap();
}

#[test]
fn rejects_inconsistent_surface_models() {
    use hs_model::surface::{BoundaryCondition, TimeSeries};
    surface_project().validate().unwrap();
    let error = |f: &dyn Fn(&mut Project)| {
        let mut p = surface_project();
        f(&mut p);
        p.validate().unwrap_err().to_string()
    };
    assert!(error(&|p| p.terrains.clear()).contains("terreno"));
    assert!(error(&|p| p.storms.clear()).contains("tormenta"));
    assert!(error(&|p| p.networks.clear()).contains("red"));
    assert!(error(&|p| p.networks[0].links[0].to = 99).contains("T1"));
    assert!(error(&|p| p.networks[0].nodes[1].name = "c1".into()).contains("repetido"));
    assert!(error(&|p| p.surface_models[0].cell_size = 0.0).contains("celda"));
    let negative = BoundaryCondition::Discharge(TimeSeries::constant(-1.0));
    assert!(
        error(&|p| p.surface_models[0].boundaries[0].condition = negative.clone())
            .contains("Arroyo")
    );
    // Lo que entra necesita una línea propia, no "el resto del contorno".
    assert!(
        error(&|p| p.surface_models[0].perimeter =
            Some(BoundaryCondition::Stage(TimeSeries::constant(1.0))))
        .contains("contorno")
    );
}

/// La línea de comandos no puede llevarse puesta una sesión ajena.
#[test]
fn reading_leaves_the_open_session_alone() {
    let d = tempfile::tempdir().unwrap();
    let mut p = Project::new("P");
    let s = ProjectStore::create(&pkg(&d), &p).unwrap();
    let saved = p.clone();
    p.scenarios.push(Scenario::new("Sin guardar"));
    s.autosave(&p).unwrap();

    assert_eq!(ProjectStore::read(&pkg(&d)).unwrap(), saved);
    assert!(ProjectStore::open_exclusive(&pkg(&d)).is_err());
    assert_eq!(s.load_recovery().unwrap(), p);
    s.close().unwrap();
    ProjectStore::open_exclusive(&pkg(&d))
        .unwrap()
        .store
        .close()
        .unwrap();
    assert!(ProjectStore::read(d.path()).is_err());
}

#[test]
fn a_project_opens_in_one_window_at_a_time() {
    let d = tempfile::tempdir().unwrap();
    let p = Project::new("P");
    let s = ProjectStore::create(&pkg(&d), &p).unwrap();
    let e = ProjectStore::open(&pkg(&d)).err().unwrap().to_string();
    assert!(e.contains("otra ventana"), "{e}");
    // La sesión que lo tiene sigue igual, y al cerrarla se puede abrir.
    assert!(pkg(&d).join("session.lock").exists());
    s.close().unwrap();
    let o = ProjectStore::open(&pkg(&d)).unwrap();
    assert!(!o.unclean_shutdown);
    o.store.close().unwrap();
}

#[test]
fn a_failed_backup_does_not_hide_the_save() {
    let d = tempfile::tempdir().unwrap();
    let mut p = Project::new("P");
    let mut s = ProjectStore::create(&pkg(&d), &p).unwrap();
    std::fs::remove_dir(pkg(&d).join("backups")).unwrap();
    std::fs::write(pkg(&d).join("backups"), b"").unwrap();
    p.info.author = "A".into();
    assert!(s.save(&p).unwrap().is_some());
    s.close().unwrap();
    assert_eq!(ProjectStore::read(&pkg(&d)).unwrap().info.author, "A");
}

/// El autoguardado de una versión anterior también se recupera.
#[test]
fn recovers_an_autosave_of_an_older_version() {
    let d = tempfile::tempdir().unwrap();
    let mut p = Project::new("P");
    let s = ProjectStore::create(&pkg(&d), &p).unwrap();
    p.info.author = "A".into();
    s.autosave(&p).unwrap();
    let c = rusqlite::Connection::open(pkg(&d).join("recovery/autosave.sqlite")).unwrap();
    c.execute_batch("DROP TABLE network; UPDATE meta SET value='5' WHERE key='schema_version'")
        .unwrap();
    drop(c);
    assert_eq!(s.load_recovery().unwrap().info.author, "A");
}
