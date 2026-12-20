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
    let p = Project::new("Original");
    let s = ProjectStore::create(&pkg(&d), &p).unwrap();
    let dest = d.path().join("Copia.hsim");
    s.duplicate_to(&dest, "Copia").unwrap();
    s.close().unwrap();
    let o = ProjectStore::open(&dest).unwrap();
    assert_eq!(o.project.info.name, "Copia");
    assert_ne!(o.project.info.id, p.info.id);
    assert_eq!(o.project.scenarios, p.scenarios);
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
