//! Cálculo en la placa de video: prueba en esta computadora y elección.
//!
//! La prueba corre en el proceso worker: si el controlador de la placa falla,
//! no arrastra a la interfaz.

use crate::app::{AppState, Level};
use crate::hydro_ui::muted;
use crate::surface_ui::thousands;
use crate::theme;
use crate::worker::{self, Worker, WorkerMessage};
use eframe::egui;
use hs_post::num;
use hs_simulation::{Measure, Processor};
use serde::{Deserialize, Serialize};

/// Clave en las preferencias de la aplicación: es de la computadora, no del
/// proyecto.
const KEY: &str = "placa-de-video";

#[derive(Clone, Default, Serialize, Deserialize)]
struct Choice {
    tests: Vec<Measure>,
    on: bool,
}

#[derive(Default)]
pub(crate) struct GpuUi {
    choice: Choice,
    job: Option<Worker>,
    error: Option<String>,
}

impl GpuUi {
    pub(crate) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        Self {
            choice: storage
                .and_then(|s| eframe::get_value(s, KEY))
                .unwrap_or_default(),
            ..Default::default()
        }
    }

    pub(crate) fn save(&self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, KEY, &self.choice);
    }

    pub(crate) fn processor(&self) -> Processor {
        if self.choice.on && self.usable() {
            Processor::Gpu
        } else {
            Processor::Cpu
        }
    }

    /// Hay una placa y calcula lo mismo que la CPU.
    fn usable(&self) -> bool {
        let t = &self.choice.tests;
        !t.is_empty() && t.iter().all(|m| !m.software && m.agrees())
    }

    pub(crate) fn busy(&self) -> bool {
        self.job.is_some()
    }
}

pub(crate) fn poll(app: &mut AppState) {
    let Some(w) = &app.gpu.job else { return };
    let Ok(m) = w.rx.try_recv() else { return };
    app.gpu.job = None;
    match m {
        WorkerMessage::Measured { tests } => {
            for t in &tests {
                app.push_log(Level::Info, format!("Placa de video: {}", line(t)));
            }
            // Se elige sola si conviene con la malla más grande.
            let on = tests.last().is_some_and(Measure::worthwhile);
            app.gpu.choice = Choice { tests, on };
        }
        WorkerMessage::Failed { error } => {
            app.push_log(
                Level::Error,
                format!("Prueba de la placa de video: {error}"),
            );
            app.gpu.choice = Choice::default();
            app.gpu.error = Some(error);
        }
        _ => {}
    }
}

fn line(m: &Measure) -> String {
    let gain = m.gain();
    let speed = if gain >= 1.0 {
        format!("{} veces más rápida", num(gain, 1))
    } else {
        format!("{} veces más lenta", num(1.0 / gain, 1))
    };
    format!(
        "con {} celdas, {speed} que la CPU; diferencia media {} mm",
        thousands(m.cells as f64),
        num(1000.0 * m.difference[0], 3)
    )
}

pub(crate) fn section(app: &mut AppState, ui: &mut egui::Ui) {
    let idle = !crate::surface_ui::running(app);
    let g = &mut app.gpu;
    let usable = g.usable();
    let mut on = g.choice.on && usable;
    let r = ui.add_enabled(
        usable,
        egui::Checkbox::new(&mut on, "Calcular en la placa de video"),
    );
    if r.changed() {
        g.choice.on = on;
    }
    if let Some(m) = g.choice.tests.first() {
        ui.label(muted(format!("{}:", m.device)));
        for m in &g.choice.tests {
            ui.label(muted(line(m)));
        }
        if m.software {
            ui.label(muted("Es un emulador, no una placa: se usa la CPU."));
        } else if !usable {
            ui.colored_label(
                theme::ERROR,
                "La placa no da el mismo resultado que la CPU: no se usa.",
            );
        }
    }
    if let Some(e) = &g.error {
        ui.colored_label(theme::ERROR, e);
    }
    ui.horizontal(|ui| {
        let again = !g.choice.tests.is_empty();
        let label = if again {
            "Probar de nuevo"
        } else {
            "Probar la placa de video"
        };
        // Con una corrida en marcha la comparación no dice nada.
        if ui
            .add_enabled(idle && g.job.is_none(), egui::Button::new(label))
            .on_hover_text("Mide velocidad y diferencias con la CPU. Tarda menos de un minuto.")
            .clicked()
        {
            g.error = None;
            match worker::spawn_measure() {
                Ok(w) => g.job = Some(w),
                Err(e) => {
                    g.error = Some(format!("no se pudo iniciar el proceso de cálculo: {e}"));
                }
            }
        }
        if g.job.is_some() {
            ui.spinner();
            ui.label("Midiendo…");
        }
    });
}
