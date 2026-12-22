//! Consultas sobre una corrida real del proyecto mínimo.

#[path = "../../hs-simulation/tests/common/mod.rs"]
mod common;

use common::{X0, Y0, project};
use hs_model::hydrology::{Hyetograph, MM_H};
use hs_model::vector::{FeatureClass, Geometry};
use hs_post::{
    Hazard, When, affected_buildings, compare, csv, discharge, hazard_map, profile, sections,
};
use hs_simulation::results::runs_dir;
use hs_simulation::{Field, Job, Run, run};
use std::path::Path;

fn simulate(root: &Path, p: &hs_model::Project, id: uuid::Uuid, name: &str) -> Run {
    let out = runs_dir(root).join(name);
    let job = Job::new(root.into(), p, id).unwrap();
    run(&job, &out, |_, _| {}, |_| {}).unwrap();
    Run::open(&out).unwrap()
}

#[test]
fn profiles_and_section_flow_agree_with_the_run() {
    let d = tempfile::tempdir().unwrap();
    let (p, id) = project(d.path());
    let r = simulate(d.path(), &p, id, "a");

    // De oeste a este, al norte del edificio.
    let line = [[X0, Y0 + 33.0], [X0 + 80.0, Y0 + 33.0]];
    let q = profile(&r, &line, When::Max).unwrap();
    assert_eq!(q.pieces.len(), 40);
    assert!((q.length() - 80.0).abs() < 1e-9);
    // 1 % de pendiente al este.
    assert!((q.bed[0] - q.bed[39] - 0.78).abs() < 1e-3);
    let max = r.load(Field::MaxDepth).unwrap();
    assert_eq!(q.depth[7], max.get(7, 3).unwrap() as f64);
    // Instante con lluvia: hay agua y velocidad.
    let f = profile(&r, &line, When::Frame(2)).unwrap();
    assert!(f.depth[30] > 0.0 && f.speed[30] > 0.0 && f.speed[30] <= q.speed[30] + 1e-6);
    // El edificio no tiene datos.
    let b = [[X0 + 20.0, Y0 + 20.0], [X0 + 50.0, Y0 + 20.0]];
    let b = profile(&r, &b, When::Max).unwrap();
    assert!(b.depth[7].is_nan() && !b.depth[0].is_nan());
    assert_eq!(b.level(7, 0.0), None);

    // Una línea de sur a norte junto a la salida: el agua va al este, que es
    // la derecha. Cerca del final de la lluvia el caudal es casi el que sale.
    let cut = [[X0 + 77.0, Y0], [X0 + 77.0, Y0 + 40.0]];
    let flow = discharge(&r, &cut).unwrap();
    assert_eq!(flow.len(), r.summary.times.len());
    let (head, cols) = r.series().unwrap();
    let k = cols[0].iter().rposition(|t| *t <= 600.0).unwrap();
    let out = head.iter().position(|h| h.contains("Salida")).unwrap();
    let ratio = flow[2].1 / cols[out][k];
    assert!((0.9..1.05).contains(&ratio), "{ratio}");
    // Al revés cambia el signo.
    let back: Vec<_> = cut.iter().rev().copied().collect();
    assert_eq!(discharge(&r, &back).unwrap()[2].1, -flow[2].1);

    // Líneas que no sirven.
    assert!(profile(&r, &line[..1], When::Max).is_err());
    assert!(discharge(&r, &[[0.0, 0.0], [1.0, 1.0]]).is_err());
    assert!(profile(&r, &line, When::Frame(99)).is_err());
}

#[test]
fn comparison_reports_where_a_bigger_storm_raises_the_water() {
    let d = tempfile::tempdir().unwrap();
    let (mut p, id) = project(d.path());
    let a = simulate(d.path(), &p, id, "a");
    let same = compare(&a, &a, 0.005).unwrap();
    assert_eq!((same.deeper, same.shallower, same.outside), (0.0, 0.0, 0.0));
    assert_eq!((same.most, same.resampled), (0.0, false));
    assert_eq!(same.wet[0], same.wet[1]);

    p.storms[0].hyetograph = Hyetograph::new(vec![0.0, 600.0], vec![1800.0 * MM_H]).unwrap();
    let b = simulate(d.path(), &p, id, "b");
    let c = compare(&a, &b, 0.005).unwrap();
    assert!(c.most > 0.01 && c.shallower == 0.0 && c.newly_dry == 0.0);
    assert!(c.wet[1] >= c.wet[0] && c.deeper > 0.0);
    // Al revés, lo mismo con el signo cambiado.
    let r = compare(&b, &a, 0.005).unwrap();
    assert_eq!((r.shallower, r.newly_dry), (c.deeper, c.newly_wet));
    assert_eq!(r.least, -c.most);

    // Con otra malla se compara por posición.
    p.surface_models[0].cell_size = 4.0;
    let f = simulate(d.path(), &p, id, "c");
    let m = compare(&b, &f, 0.005).unwrap();
    assert!(m.resampled && m.wet[0] > 0.0);
    // Cambiar la malla mueve el resultado menos que multiplicar la lluvia.
    assert!(m.most < 2.0 * c.most);
}

#[test]
fn hazard_and_buildings() {
    let d = tempfile::tempdir().unwrap();
    let (mut p, id) = project(d.path());
    p.storms[0].hyetograph = Hyetograph::new(vec![0.0, 600.0], vec![1800.0 * MM_H]).unwrap();
    let r = simulate(d.path(), &p, id, "a");
    let (_, class) = hazard_map(&r, 0.01).unwrap();
    assert!(class.iter().flatten().all(|h| *h == Hazard::H1));
    assert_eq!(class[10 * 40 + 17], None, "dentro del edificio");

    let shapes = [
        common::rect(30.0, 15.0, 40.0, 25.0),
        common::rect(-90.0, 0.0, -80.0, 9.0),
    ];
    let a = affected_buildings(&r, &shapes, 0.01).unwrap();
    assert_eq!(a.len(), 1);
    // El agua se acumula contra la pared oeste, aguas arriba.
    let max = r.load(Field::MaxDepth).unwrap();
    assert!(a[0].depth >= max.get(14, 10).unwrap() as f64 - 1e-9);
    assert!(a[0].arrival.is_some_and(|t| t < 600.0) && a[0].hazard == Hazard::H1);
    assert_eq!(a[0].at, [X0 + 35.0, Y0 + 20.0]);
    // Con un umbral mayor que el tirante no hay ninguno.
    assert!(affected_buildings(&r, &shapes, 5.0).unwrap().is_empty());
}

#[test]
fn csv_opens_in_a_spreadsheet() {
    let d = tempfile::tempdir().unwrap();
    let (p, id) = project(d.path());
    let r = simulate(d.path(), &p, id, "a");
    let mut layer = p.vectors[0].clone();
    for x in [60.0, 70.0] {
        let g = Geometry::LineString(vec![[X0 + x, Y0, 0.0], [X0 + x, Y0 + 40.0, 0.0]]);
        layer.push(FeatureClass::Section, String::new(), g, false);
    }
    let crs = r.load(Field::MaxDepth).unwrap().crs.unwrap();
    let s = sections(&[layer], &crs).unwrap();
    assert_eq!(s[1].name, "Sección 2");
    let files = csv::export_run(&r, &s, &d.path().join("tablas")).unwrap();
    assert_eq!(files.len(), 4);
    let text = std::fs::read_to_string(&files[1]).unwrap();
    assert_eq!(text.lines().count(), 1 + r.summary.times.len());
    let text = std::fs::read_to_string(&files[3]).unwrap();
    assert_eq!(text.lines().count(), 1 + 20);
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with('\u{feff}') && text.contains("\r\n") && !text.contains('.'));
    let (head, cols) = r.series().unwrap();
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    assert_eq!(lines.next().unwrap(), head.join(";"));
    let last: Vec<f64> = lines
        .last()
        .unwrap()
        .split(';')
        .map(|v| v.replace(',', ".").parse().unwrap())
        .collect();
    assert_eq!(last[0], *cols[0].last().unwrap());
    assert_eq!(last.len(), head.len());
}
