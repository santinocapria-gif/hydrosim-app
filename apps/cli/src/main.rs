//! `hydrosim`: interfaz de línea de comandos.

use anyhow::Result;
use clap::{Parser, Subcommand};
use hs_model::Project;
use hs_project::ProjectStore;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "hydrosim",
    version,
    about = "HYDROSIM — ejecución sin interfaz gráfica"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Crea un proyecto nuevo (carpeta .hsim).
    New {
        path: PathBuf,
        #[arg(long)]
        name: String,
    },
    /// Muestra información de un proyecto.
    Info { path: PathBuf },
    /// Importa un DEM al proyecto (copia inmutable + capa de trabajo).
    TerrainImport {
        project: PathBuf,
        file: PathBuf,
        /// CRS a asignar si el archivo no lo declara (p. ej. EPSG:5347).
        #[arg(long)]
        crs: Option<String>,
    },
    /// Importa un plano DXF/DWG como capa vectorial. Clases sugeridas por
    /// nombre de capa; CRS = el del proyecto salvo `--crs`.
    CadImport {
        project: PathBuf,
        file: PathBuf,
        /// Factor a metros (por defecto, según INSUNITS; 1 si no declara).
        #[arg(long)]
        scale: Option<f64>,
        #[arg(long)]
        crs: Option<String>,
    },
    /// Importa una red de drenaje desde un .inp de SWMM en unidades métricas.
    NetworkImport {
        project: PathBuf,
        file: PathBuf,
        /// CRS de las coordenadas; por defecto, el del proyecto.
        #[arg(long)]
        crs: Option<String>,
    },
    /// Exporta una red del proyecto a .inp para abrirla en SWMM.
    NetworkExport {
        project: PathBuf,
        file: PathBuf,
        /// Nombre de la red (se puede omitir si hay una sola).
        #[arg(long)]
        network: Option<String>,
        /// Duración de la simulación (h).
        #[arg(long, default_value_t = 6.0)]
        hours: f64,
    },
    /// Corre un modelo de superficie 2D del proyecto, con su red si tiene.
    Surface {
        project: PathBuf,
        /// Nombre del modelo (se puede omitir si hay uno solo).
        #[arg(long)]
        model: Option<String>,
        /// Carpeta de resultados; por defecto, dentro del proyecto.
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Corre una red SWMM (.inp en CMS) e informa el balance de continuidad.
    Swmm {
        inp: PathBuf,
        #[arg(long, default_value = ".")]
        out_dir: PathBuf,
    },
}

/// El elemento con ese nombre, o el único que hay.
fn pick<'a, T>(
    all: &'a [T],
    name: Option<&str>,
    label: fn(&T) -> &String,
    option: &str,
) -> Result<&'a T> {
    match (name, all) {
        (Some(n), _) => all.iter().find(|t| label(t) == n),
        (None, [one]) => Some(one),
        _ => None,
    }
    .ok_or_else(|| {
        let names: Vec<_> = all.iter().map(|t| label(t).as_str()).collect();
        anyhow::anyhow!("indicá {option}; hay: {}", names.join(", "))
    })
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::New { path, name } => {
            let store = ProjectStore::create(&path, &Project::new(name))?;
            println!("Proyecto creado: {}", store.root().display());
            store.close()?;
        }
        Cmd::Info { path } => {
            let o = ProjectStore::open(&path)?;
            let p = &o.project;
            println!("Nombre:      {}", p.info.name);
            println!("Id:          {}", p.info.id);
            println!(
                "CRS:         {}",
                p.info.crs.as_deref().unwrap_or("(sin definir)")
            );
            println!("Creado:      {}", p.info.created_utc);
            println!(
                "Escenarios:  {}",
                p.scenarios
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            for t in &p.terrains {
                println!(
                    "Terreno:     {} — {}×{} celdas de {:.3}, {}{}",
                    t.name,
                    t.width,
                    t.height,
                    t.cell_size(),
                    t.crs_label,
                    if t.is_original() { "" } else { " (derivado)" }
                );
            }
            for v in &p.vectors {
                println!(
                    "Geometría:   {} — {} elementos, {}",
                    v.name,
                    v.features.len(),
                    v.crs_label
                );
            }
            println!(
                "Hidrología:  {} materiales, {} tormentas, {} subcuencas",
                p.materials.len(),
                p.storms.len(),
                p.subcatchments.len()
            );
            for n in &p.networks {
                println!(
                    "Red:         {} — {} nodos, {} enlaces, {} sumideros, {}",
                    n.name,
                    n.nodes.len(),
                    n.links.len(),
                    n.inlets.len(),
                    n.crs_label
                );
            }
            for m in &p.surface_models {
                println!(
                    "Modelo 2D:   {} — celda {} m, {} bordes, {:.0} s",
                    m.name,
                    m.cell_size,
                    m.boundaries.len(),
                    m.duration_s
                );
            }
            if o.unclean_shutdown {
                println!("ADVERTENCIA: la última sesión no se cerró correctamente.");
            }
            if o.recovery_available {
                println!("Hay un autoguardado disponible para recuperar (abrir en la aplicación).");
            }
            // Sólo lectura: no se toca el autoguardado ni se marca la sesión.
            if !o.unclean_shutdown {
                o.store.close()?;
            }
        }
        Cmd::TerrainImport { project, file, crs } => {
            let mut o = ProjectStore::open(&project)?;
            let crs = crs.map(|c| hs_gis::Crs::from_user_input(&c)).transpose()?;
            let name = file
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or("Terreno".into());
            let (layer, _) = hs_terrain::import_raster(o.store.root(), &file, &name, crs)?;
            println!(
                "Importado: {} ({}×{}, {})",
                layer.name, layer.width, layer.height, layer.crs_label
            );
            for w in &layer.warnings {
                println!("  ADVERTENCIA: {w}");
            }
            if o.project.info.crs.is_none() {
                o.project.info.crs = layer.crs_wkt.as_ref().and(Some(
                    layer
                        .crs_label
                        .split(" — ")
                        .next()
                        .unwrap_or("")
                        .to_string(),
                ));
            }
            o.project.terrains.push(layer);
            o.store.save(&o.project)?;
            o.store.close()?;
        }
        Cmd::CadImport {
            project,
            file,
            scale,
            crs,
        } => {
            hs_gis::init();
            let mut o = ProjectStore::open(&project)?;
            let def = crs
                .or(o.project.info.crs.clone())
                .ok_or_else(|| anyhow::anyhow!("el proyecto no tiene CRS: usá --crs EPSG:xxxx"))?;
            let crs = hs_gis::Crs::from_user_input(&def)?;
            let probe = hs_cad::read_cad(&file, 0.02)?;
            let unit = hs_cad::insunits_to_meters(probe.insunits).map(|u| u.1);
            let scale = scale.or(unit).unwrap_or(1.0);
            let d = hs_cad::read_cad(&file, 0.02 / scale)?;
            let opts = hs_cad::ImportOptions {
                scale,
                layer_classes: d
                    .layers
                    .keys()
                    .map(|k| (k.clone(), Some(hs_cad::guess_class(k))))
                    .collect(),
            };
            let name = file
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or("CAD".into());
            let mut layer = hs_cad::to_vector_layer(&d, &name, crs.label(), crs.wkt.clone(), &opts);
            layer.source_path = Some(file.display().to_string());
            layer.source_copy = Some(hs_cad::store_source(
                o.store.root(),
                &layer.id.to_string(),
                &file,
            )?);
            for r in &layer.import_report {
                println!("  {r}");
            }
            for (k, c) in &opts.layer_classes {
                if let Some(c) = c {
                    println!("  capa {k} → {}", c.label());
                }
            }
            if o.project.info.crs.is_none() {
                o.project.info.crs = Some(def);
            }
            o.project.vectors.push(layer);
            o.store.save(&o.project)?;
            o.store.close()?;
        }
        Cmd::NetworkImport { project, file, crs } => {
            hs_gis::init();
            let mut o = ProjectStore::open(&project)?;
            let def = crs
                .or(o.project.info.crs.clone())
                .ok_or_else(|| anyhow::anyhow!("el proyecto no tiene CRS: usá --crs EPSG:xxxx"))?;
            let crs = hs_gis::Crs::from_user_input(&def)?;
            let name = file
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or("Red".into());
            let text = hs_network::inp::read_text(&file)?;
            let n = hs_network::inp::read(&text, &name, crs.label(), crs.wkt.clone())?;
            println!(
                "Importada: {} ({} nodos, {} enlaces, {} sumideros)",
                n.name,
                n.nodes.len(),
                n.links.len(),
                n.inlets.len()
            );
            for r in &n.import_report {
                println!("  {r}");
            }
            if let Err(e) = n.validate_to_run() {
                println!("  ADVERTENCIA: todavía no se puede correr: {e}");
            }
            if o.project.info.crs.is_none() {
                o.project.info.crs = Some(def);
            }
            o.project.networks.push(n);
            o.store.save(&o.project)?;
            o.store.close()?;
        }
        Cmd::NetworkExport {
            project,
            file,
            network,
            hours,
        } => {
            let o = ProjectStore::open(&project)?;
            let p = o.project;
            o.store.close()?;
            let n = pick(&p.networks, network.as_deref(), |n| &n.name, "--network")?;
            std::fs::write(
                &file,
                hs_network::inp::write(
                    n,
                    &hs_network::inp::InpOptions::standalone(hours * 3600.0),
                )?,
            )?;
            println!("Exportada: {}", file.display());
        }
        Cmd::Surface {
            project,
            model,
            out_dir,
        } => {
            let o = ProjectStore::open(&project)?;
            let (p, root) = (o.project, o.store.root().to_path_buf());
            o.store.close()?;
            let m = pick(&p.surface_models, model.as_deref(), |m| &m.name, "--model")?;
            let dir = out_dir.unwrap_or_else(|| hs_simulation::results::new_run_dir(&root, m));
            let job = hs_simulation::Job::new(root, &p, m.id)?;
            let mut shown = 0;
            let mut before = Vec::new();
            let s = hs_simulation::run(
                &job,
                &dir,
                |cells, warnings| {
                    println!("{cells} celdas activas");
                    for w in warnings {
                        println!("  ADVERTENCIA: {w}");
                    }
                    before = warnings.to_vec();
                },
                |p| {
                    let pct = (100.0 * p.time_s / p.duration_s) as i32;
                    if pct >= shown + 10 {
                        shown = pct;
                        println!("{pct:>4} %  t = {:.0} s, dt = {:.3} s", p.time_s, p.dt_s);
                    }
                },
            )?;
            let b = &s.balance;
            println!("{} pasos en {:.1} s", s.steps, s.wall_s);
            println!(
                "Lluvia {:.3} m³, entrada {:.3}, infiltración {:.3}, salida {:.3}, queda {:.3}",
                b.rain, b.inflow, b.infiltration, b.outflow, b.storage
            );
            println!("Error de volumen (superficie): {:.1e}", b.relative_error);
            if let Some(n) = &s.network {
                let b = &n.balance;
                println!(
                    "Red '{}': captado {:.3} m³, devuelto por bocas {:.3}, por descargas {:.3}, salida {:.3}, queda {:.3}",
                    n.name,
                    b.captured,
                    b.surcharged,
                    b.discharged,
                    b.network_outflow,
                    b.network_storage
                );
                println!(
                    "Error de volumen (superficie y red): {:.3} %; continuidad de SWMM {:.3} %",
                    100.0 * b.relative_error,
                    n.swmm_continuity_pct
                );
            }
            println!(
                "Máximos: tirante {:.3} m, velocidad {:.2} m/s",
                s.max_depth, s.max_speed
            );
            // Las advertencias de la preparación ya se mostraron.
            for w in s.warnings.iter().filter(|w| !before.contains(w)) {
                println!("ADVERTENCIA: {w}");
            }
            println!("Resultados: {}", dir.display());
        }
        Cmd::Swmm { inp, out_dir } => {
            std::fs::create_dir_all(&out_dir)?;
            let stem = inp
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("red")
                .to_string();
            let rpt = out_dir.join(format!("{stem}.rpt"));
            let out = out_dir.join(format!("{stem}.out"));
            let mut e = hs_network::SwmmEngine::open(&inp, &rpt, &out)?;
            e.start(true)?;
            let mut steps = 0u64;
            while e.step()?.is_some() {
                steps += 1;
            }
            let mb = e.end()?;
            e.report()?;
            println!("SWMM {} — {steps} pasos", hs_network::engine_version());
            println!("Error de continuidad escorrentía: {:.3} %", mb.runoff_pct);
            println!(
                "Error de continuidad ruteo:       {:.3} %",
                mb.flow_routing_pct
            );
            println!("Reporte: {}", rpt.display());
        }
    }
    Ok(())
}
