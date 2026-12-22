//! Tiempo y memoria de una corrida completa con una malla grande: terreno
//! sintético, lluvia, resultados escritos y leídos. Uso:
//! `cargo run --release -p hs-simulation --example malla_grande [lado] [segundos] [gpu]`

use hs_gis::{Crs, GeoTransform, Raster, write_geotiff};
use hs_model::Project;
use hs_model::hydrology::{Hyetograph, InfiltrationModel, MM_H, Material, Storm};
use hs_model::surface::{BoundaryCondition, SurfaceModel};
use hs_simulation::{Job, Processor, Run, prepare, run};
use std::time::Instant;
use uuid::Uuid;

/// Pico de memoria del proceso (MB); sólo en Linux.
fn peak() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            let l = s.lines().find(|l| l.starts_with("VmHWM"))?;
            let kb: f64 = l.split_whitespace().nth(1)?.parse().ok()?;
            Some(format!("{:.0} MB", kb / 1024.0))
        })
        .unwrap_or_else(|| "sin dato".into())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |k: usize, d: f64| args.get(k).and_then(|a| a.parse().ok()).unwrap_or(d);
    let (n, seconds) = (number(0, 1000.0) as usize, number(1, 20.0));
    let dir = std::env::temp_dir().join(format!("hydrosim-malla-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("carpeta temporal");

    let clock = Instant::now();
    let lap = |what: &str| {
        println!(
            "{:>7.1} s  {:>9}  {what}",
            clock.elapsed().as_secs_f64(),
            peak()
        )
    };
    let crs = Crs::from_epsg(5347).expect("EPSG conocido");
    let data = (0..n * n)
        .map(|k| {
            let (x, y) = ((k % n) as f32, (k / n) as f32);
            100.0 - 0.005 * x + 0.3 * (0.05 * x).sin() * (0.07 * y).cos()
        })
        .collect();
    let geo = GeoTransform::north_up(5_640_000.0, 6_170_000.0, 1.0);
    let dem = Raster::new(n, n, geo, Some(crs), data).expect("ráster válido");
    let source = dir.join("dem.tif");
    write_geotiff(&source, &dem).expect("se puede escribir");
    drop(dem);
    let (terrain, _) = hs_terrain::import_raster(&dir, &source, "DEM", None).expect("importa");
    lap(&format!("terreno de {n} × {n} importado"));

    let mut p = Project::new("Malla grande");
    p.materials = vec![Material {
        id: Uuid::new_v4(),
        name: "Suelo".into(),
        manning_n: 0.03,
        depression_m: 0.001,
        infiltration: InfiltrationModel::Constant {
            rate_m_s: 5.0 * MM_H,
        },
        source: "prueba".into(),
    }];
    p.storms = vec![Storm {
        id: Uuid::new_v4(),
        name: "Tormenta".into(),
        hyetograph: Hyetograph::new(vec![0.0, 3600.0], vec![100.0 * MM_H]).expect("válido"),
        description: String::new(),
    }];
    let id = Uuid::new_v4();
    p.surface_models.push(SurfaceModel {
        id,
        name: "Base".into(),
        terrain: terrain.id,
        cell_size: 1.0,
        domain: None,
        building_layers: vec![],
        default_material: p.materials[0].id,
        zones: vec![],
        boundaries: vec![],
        perimeter: Some(BoundaryCondition::FreeFall),
        storm: Some(p.storms[0].id),
        duration_s: seconds,
        output_every_s: seconds / 2.0,
        network: None,
        network_step_s: None,
        equations: Default::default(),
        coarsening: None,
        crests: vec![],
    });
    p.terrains.push(terrain);
    let mut job = Job::new(dir.clone(), &p, id).expect("modelo válido");
    if args.iter().any(|a| a == "gpu") {
        job.processor = Processor::Gpu;
    }
    drop(prepare(&job).expect("malla"));
    lap("malla armada (una vez de más, para medirla)");
    let out = dir.join("corrida");
    let s = run(&job, &out, |_, _| (), |_| ()).expect("corre");
    lap(&format!(
        "{seconds} s simulados en {} pasos, 3 instantes ({}); error de volumen {:.0e}",
        s.steps,
        s.device.as_deref().unwrap_or("CPU"),
        s.balance.relative_error
    ));
    let r = Run::open(&out).expect("se puede leer");
    let bytes: u64 = std::fs::read_dir(&r.dir)
        .expect("carpeta de la corrida")
        .filter_map(|e| Some(e.ok()?.metadata().ok()?.len()))
        .sum();
    println!("{:.0} MB de resultados", bytes as f64 / 1e6);
    let _ = std::fs::remove_dir_all(&dir);
}
