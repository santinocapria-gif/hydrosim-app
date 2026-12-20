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
    /// Corre una red SWMM (.inp en CMS) e informa el balance de continuidad.
    Swmm {
        inp: PathBuf,
        #[arg(long, default_value = ".")]
        out_dir: PathBuf,
    },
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
