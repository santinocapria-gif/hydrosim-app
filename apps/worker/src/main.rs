//! `hydrosim-worker`: ejecuta simulaciones en un proceso separado de la GUI.
//!
//! Un mensaje JSON por línea en stdout (ver [`WorkerMessage`]). La GUI lee
//! stdout; los logs van a stderr.

use clap::{Parser, Subcommand};
use hs_network::{ObjectKind, SwmmEngine};
use hs_simulation::protocol::WorkerMessage;
use std::io::Write;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "hydrosim-worker", version)]
struct Args {
    #[command(subcommand)]
    job: Job,
}

#[derive(Subcommand)]
enum Job {
    /// Corre una red SWMM (.inp, FLOW_UNITS CMS) y reporta progreso y balance.
    Swmm {
        #[arg(long)]
        inp: PathBuf,
        /// Carpeta para .rpt y .out.
        #[arg(long)]
        out_dir: PathBuf,
    },
    /// Corre un modelo de superficie 2D. Recibe por stdin el JSON de
    /// `hs_simulation::Job`.
    Surface {
        /// Carpeta nueva para los resultados.
        #[arg(long)]
        out_dir: PathBuf,
    },
    /// Compara la placa de video con la CPU.
    Measure,
}

fn send(msg: &WorkerMessage) {
    let mut out = std::io::stdout().lock();
    let _ = serde_json::to_writer(&mut out, msg);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn run_swmm(inp: PathBuf, out_dir: PathBuf) -> Result<(), String> {
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let stem = inp
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("red")
        .to_string();
    let rpt = out_dir.join(format!("{stem}.rpt"));
    let out = out_dir.join(format!("{stem}.out"));
    let mut e = SwmmEngine::open(&inp, &rpt, &out).map_err(|e| e.to_string())?;
    send(&WorkerMessage::Started {
        engine_version: hs_network::engine_version(),
        nodes: e.count(ObjectKind::Node),
        links: e.count(ObjectKind::Link),
    });
    e.start(true).map_err(|e| e.to_string())?;
    let (mut steps, mut last, mut last_report) = (0u64, 0.0, 0.0);
    while let Some(t) = e.step().map_err(|e| e.to_string())? {
        steps += 1;
        last = t;
        if t - last_report >= 300.0 {
            send(&WorkerMessage::Progress { elapsed_s: t });
            last_report = t;
        }
    }
    let mb = e.end().map_err(|e| e.to_string())?;
    e.report().map_err(|e| e.to_string())?;
    send(&WorkerMessage::Finished {
        steps,
        elapsed_s: last,
        runoff_continuity_pct: mb.runoff_pct,
        routing_continuity_pct: mb.flow_routing_pct,
        report: rpt,
    });
    Ok(())
}

fn run_surface(out_dir: PathBuf) -> Result<(), String> {
    let job = serde_json::from_reader(std::io::stdin().lock())
        .map_err(|e| format!("trabajo ilegible: {e}"))?;
    hs_simulation::run(
        &job,
        &out_dir,
        |active_cells, warnings| {
            send(&WorkerMessage::SurfaceStarted {
                active_cells,
                warnings: warnings.to_vec(),
            })
        },
        |p| send(&WorkerMessage::SurfaceProgress(p)),
    )
    .map_err(|e| e.to_string())?;
    send(&WorkerMessage::SurfaceFinished { dir: out_dir });
    Ok(())
}

fn run_measure() -> Result<(), String> {
    let tests = hs_simulation::TEST_SIDES
        .iter()
        .map(|side| hs_simulation::measure(*side))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    send(&WorkerMessage::Measured { tests });
    Ok(())
}

fn main() {
    let args = Args::parse();
    let result = match args.job {
        Job::Swmm { inp, out_dir } => run_swmm(inp, out_dir),
        Job::Surface { out_dir } => run_surface(out_dir),
        Job::Measure => run_measure(),
    };
    if let Err(error) = result {
        send(&WorkerMessage::Failed { error });
        std::process::exit(1);
    }
}
