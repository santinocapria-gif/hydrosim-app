//! `hydrosim-validate`: corre la batería y escribe el informe.

use anyhow::{Context, Result, bail};
use clap::Parser;
use hs_validation::{CASES, data, model, report};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Parser)]
#[command(about = "Corre los casos de validación de HYDROSIM")]
struct Args {
    /// Casos a correr; sin ninguno, todos.
    cases: Vec<String>,
    /// Lista los casos y termina.
    #[arg(long)]
    list: bool,
    /// Baja los datos de terceros que no se distribuyen con el código.
    #[arg(long)]
    fetch: bool,
    /// Hace los pasos hidráulicos en la placa de video (o en su emulador), para
    /// comprobar que concuerda. No sirve para el informe, que es de la CPU.
    #[arg(long, conflicts_with = "report")]
    gpu: bool,
    /// Actualiza este informe (`docs/VALIDATION_REPORT.md`). Exige correr todos.
    #[arg(long)]
    report: Option<PathBuf>,
    /// Guarda los gráficos en esta carpeta.
    #[arg(long)]
    charts: Option<PathBuf>,
}

fn main() -> Result<()> {
    let a = Args::parse();
    hs_gis::init();
    if a.list {
        for c in CASES {
            println!("{}", c.id);
        }
        return Ok(());
    }
    if a.fetch {
        println!("{} archivos bajados", data::fetch()?);
    }
    if let Some(u) = a.cases.iter().find(|u| !CASES.iter().any(|c| c.id == **u)) {
        bail!("no existe el caso '{u}' (ver --list)");
    }
    if a.report.is_some() && !a.cases.is_empty() {
        bail!("el informe se arma con todos los casos");
    }
    if a.gpu {
        let d = hs_gpu::Device::open()?;
        println!("Placa de video: {}", d.name());
        model::use_gpu(true);
    }
    let ready = data::has_external();
    let mut all = Vec::new();
    for c in CASES {
        if !a.cases.is_empty() && !a.cases.iter().any(|u| u == c.id) {
            continue;
        }
        if c.external && !ready {
            if a.report.is_some() || !a.cases.is_empty() {
                bail!("'{}' necesita datos externos: correr con --fetch", c.id);
            }
            println!("{}: omitido, faltan datos externos (--fetch)", c.id);
            continue;
        }
        let start = Instant::now();
        let mut o = (c.run)().with_context(|| format!("caso {}", c.id))?;
        o.seconds = start.elapsed().as_secs_f64();
        if a.gpu {
            let [cpu, gpu] = model::runs();
            println!("{gpu} corridas en la placa y {cpu} en la CPU hasta acá");
        }
        println!(
            "{} {} ({:.0} s)",
            if o.passed() { "✓" } else { "✗" },
            o.id,
            o.seconds
        );
        for k in &o.checks {
            let mark = if k.ok { " " } else { "✗" };
            println!("  {mark} {}: {} (límite: {})", k.what, k.value, k.limit);
        }
        if !o.conserves() {
            println!("  ✗ error relativo de volumen por corrida: {:?}", o.mass);
        }
        if !a.cases.is_empty() {
            for t in &o.tables {
                println!("  {}\n    {}", t.title, t.header.join(" | "));
                for r in &t.rows {
                    println!("    {}", r.join(" | "));
                }
            }
        }
        all.push(o);
    }
    let folder = a
        .charts
        .or_else(|| Some(a.report.as_ref()?.parent()?.join("validation")));
    if let Some(d) = folder {
        std::fs::create_dir_all(&d)?;
        for (name, svg) in all.iter().flat_map(|o| &o.charts) {
            std::fs::write(d.join(format!("{name}.svg")), svg)?;
        }
    }
    if let Some(path) = a.report {
        let mut text = std::fs::read_to_string(&path)?.replace("\r\n", "\n");
        for (name, body) in [
            ("resumen", report::summary(&all)),
            ("balance", report::mass(&all)),
            ("detalle", report::details(&all, "validation")),
        ] {
            text = report::fill(&text, name, &body)
                .with_context(|| format!("el informe no tiene la sección '{name}'"))?;
        }
        std::fs::write(&path, text)?;
    }
    let failed = all.iter().filter(|o| !o.passed()).count();
    if failed > 0 {
        println!("{failed} de {} casos no cumplen", all.len());
        std::process::exit(1);
    }
    println!("{} casos, todos cumplen", all.len());
    Ok(())
}
