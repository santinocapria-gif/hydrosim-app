//! HYDROSIM — aplicación de escritorio.
//!
//! Fase 1: layout profesional acoplable, ciclo de vida del proyecto
//! (nuevo/abrir/guardar/duplicar/cerrar, autoguardado, recuperación),
//! registro de actividad y ejecución de redes SWMM en el proceso worker.
//! Las vistas que pertenecen a fases futuras se muestran como tales.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod gpu_ui;
mod hydro_ui;
mod network_ui;
mod playback;
mod post_ui;
mod surface_ui;
mod terrain_ui;
mod theme;
mod vector_ui;
mod view3d;
mod worker;

fn main() -> eframe::Result<()> {
    let log_dir = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("HYDROSIM")
        .join("logs");
    let _guard = hs_core::logging::init(&log_dir, "hydrosim-desktop.log").ok();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "HYDROSIM iniciado");
    hs_gis::init();
    tracing::info!("{}", hs_gis::versions());

    // Argumento opcional: carpeta .hsim a abrir al iniciar.
    let open = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("HYDROSIM")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "HYDROSIM",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::HydrosimApp::new(cc, open)))
        }),
    )
}
