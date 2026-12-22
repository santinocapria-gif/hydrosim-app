//! Resultados derivados: secciones, comparación, informe y exportación.
//!
//! Todo se calcula de los archivos de la corrida, en segundo plano.

use crate::app::{AppState, Level};
use crate::hydro_ui::{muted, nice_step, unit_drag};
use crate::surface_ui::{self, combo, line_plot, run_label};
use crate::terrain_ui::MapXform;
use crate::theme;
use eframe::egui::{self, Color32, Stroke};
use hs_model::vector::VectorLayer;
use hs_post::{Comparison, Profile, Section, When};
use hs_simulation::Run;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

const MIN: f64 = 60.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Surface,
    Network,
    Sections,
    Compare,
    Export,
}

/// Perfil de máximos y caudal estimado de una sección.
struct Cut {
    section: Section,
    profile: Profile,
    flow: Vec<(f64, f64)>,
}

/// Corrida y versión de la geometría de la que salió algo.
type SectionsKey = (PathBuf, u64);
/// Primera corrida, segunda y tirante mínimo.
type CompareKey = (PathBuf, PathBuf, f64);
type Pending<K, T> = Option<(K, Receiver<Result<T, String>>)>;

/// Avance de una exportación, compartido con su hilo.
#[derive(Default)]
pub(crate) struct Progress {
    pub(crate) done: AtomicUsize,
    pub(crate) total: AtomicUsize,
    pub(crate) cancel: AtomicBool,
}

struct Export {
    what: &'static str,
    progress: Arc<Progress>,
    /// `false`: cancelada.
    rx: Receiver<Result<bool, String>>,
    path: PathBuf,
}

pub(crate) struct PostUi {
    pub(crate) tab: Tab,
    other: Option<PathBuf>,
    /// Tirante desde el que se considera inundado (m).
    wet: f64,
    notes: String,
    /// Instantes guardados por segundo de video.
    rate: f64,
    with_comparison: bool,
    section: usize,
    cuts: Option<(SectionsKey, Result<Vec<Cut>, String>)>,
    cuts_job: Pending<SectionsKey, Vec<Cut>>,
    comparison: Option<(CompareKey, Result<Comparison, String>)>,
    comparison_job: Pending<CompareKey, Comparison>,
    export: Option<Export>,
}

impl Default for PostUi {
    fn default() -> Self {
        Self {
            tab: Tab::Surface,
            other: None,
            wet: 0.05,
            notes: String::new(),
            rate: 5.0,
            with_comparison: false,
            section: 0,
            cuts: None,
            cuts_job: None,
            comparison: None,
            comparison_job: None,
            export: None,
        }
    }
}

impl PostUi {
    pub(crate) fn other(&self) -> Option<&PathBuf> {
        self.other.as_ref()
    }
}

impl Drop for PostUi {
    fn drop(&mut self) {
        if let Some(e) = &self.export {
            e.progress.cancel.store(true, Ordering::Relaxed);
        }
    }
}

pub(crate) fn busy(app: &AppState) -> bool {
    let p = &app.post;
    p.cuts_job.is_some() || p.comparison_job.is_some() || p.export.is_some()
}

/// Si terminó, el resultado con su clave.
fn take<K, T>(job: &mut Pending<K, T>) -> Option<(K, Result<T, String>)> {
    let r = match job.as_ref()?.1.try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err("el cálculo se interrumpió".into()),
    };
    job.take().map(|(k, _)| (k, r))
}

fn spawn<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Receiver<Result<T, String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || drop(tx.send(f())));
    rx
}

pub(crate) fn poll(app: &mut AppState) {
    let p = &mut app.post;
    if let Some(r) = take(&mut p.cuts_job) {
        p.cuts = Some(r);
    }
    if let Some(r) = take(&mut p.comparison_job) {
        p.comparison = Some(r);
    }
    if let Some(e) = &p.export {
        let r = match e.rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("se interrumpió".into()),
            Ok(r) => r,
        };
        let (what, path) = (e.what, e.path.display().to_string());
        p.export = None;
        match r {
            Ok(true) => app.push_log(Level::Info, format!("{what}: {path}")),
            Ok(false) => app.push_log(Level::Info, format!("{what}: cancelado")),
            Err(e) => app.push_log(Level::Error, format!("{what}: {e}")),
        }
    }
}

fn layers(app: &AppState) -> Vec<VectorLayer> {
    app.open
        .as_ref()
        .map_or(Vec::new(), |o| o.project.vectors.clone())
}

/// Las secciones del proyecto en el CRS de la corrida.
fn sections_of(run: &Run, layers: &[VectorLayer]) -> Result<Vec<Section>, String> {
    let read = || {
        let crs = run.load(hs_simulation::Field::MaxDepth)?.crs;
        let crs = crs.ok_or_else(|| hs_core::HsError::CorruptProject("falta el CRS".into()))?;
        hs_post::sections(layers, &crs)
    };
    read().map_err(|e| e.to_string())
}

pub(crate) fn panel(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(run) = surface_ui::chosen_run(app).cloned() else {
        return;
    };
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .id_salt("post_scroll")
        .show(ui, |ui| match app.post.tab {
            Tab::Sections => sections(app, ui, &run),
            Tab::Compare => comparison(app, ui, &run),
            Tab::Export => export(app, ui, &run),
            Tab::Surface | Tab::Network => {}
        });
}

// ------------------------------------------------------------- secciones

fn sections(app: &mut AppState, ui: &mut egui::Ui, run: &Run) {
    let (revision, _) = crate::vector_ui::visible(app);
    let key = (run.dir.clone(), revision);
    let known = app.post.cuts.as_ref().is_some_and(|c| c.0 == key)
        || app.post.cuts_job.as_ref().is_some_and(|c| c.0 == key);
    if !known {
        let (run, layers) = (run.clone(), layers(app));
        let rx = spawn(move || {
            sections_of(&run, &layers)?
                .into_iter()
                .map(|section| {
                    let profile = hs_post::profile(&run, &section.points, When::Max)?;
                    let flow = hs_post::discharge(&run, &section.points)?;
                    Ok(Cut {
                        section,
                        profile,
                        flow,
                    })
                })
                .collect::<hs_core::HsResult<_>>()
                .map_err(|e| e.to_string())
        });
        app.post.cuts_job = Some((key, rx));
    }
    if app.post.cuts_job.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Leyendo los instantes de la corrida…");
        });
    }
    let min = surface_ui::min_depth(app);
    let p = &mut app.post;
    let cuts = match &p.cuts {
        Some((k, r)) if k.0 == run.dir => match r {
            Ok(c) => c,
            Err(e) => {
                ui.colored_label(theme::ERROR, e);
                return;
            }
        },
        _ => return,
    };
    if cuts.is_empty() {
        ui.label(muted(
            "Dibujá una línea en la Vista 2D y dale la clase \"Sección de resultados\".",
        ));
        return;
    }
    p.section = p.section.min(cuts.len() - 1);
    let items: Vec<_> = cuts
        .iter()
        .enumerate()
        .map(|(k, c)| (k, c.section.name.clone()))
        .collect();
    combo(ui, "section", &mut p.section, &items);
    let c = &cuts[p.section];
    // El instante de la línea de tiempo, si es de esta corrida.
    let now = (app.playback.directory() == Some(&run.dir))
        .then(|| Some((app.playback.scene()?.1.clone(), app.playback.view()?)))
        .flatten()
        .and_then(|(scene, v)| {
            let t = app.playback.frame_time(v.a.0)?;
            let p = hs_post::profile_at(&scene.bed, &v.a.1, &c.section.points).ok()?;
            Some((t, p))
        });
    // Lo que quede del panel, dentro de lo legible.
    let height = ui.available_height().clamp(140.0, 320.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            section_plot(ui, height, &c.profile, now.as_ref(), min);
        });
        ui.vertical(|ui| {
            let (t, q): (Vec<f64>, Vec<f64>) = c.flow.iter().copied().unzip();
            line_plot(ui, "Caudal estimado [m³/s]", "m³/s", &t, &q, true);
            ui.label(muted(
                "Con el tirante y la velocidad guardados. Positivo hacia la derecha de quien recorre la línea.",
            ));
        });
    });
}

/// Terreno, agua en el instante mostrado y nivel máximo a lo largo de la línea.
fn section_plot(
    ui: &mut egui::Ui,
    height: f32,
    max: &Profile,
    now: Option<&(f64, Profile)>,
    min: f64,
) {
    let size = egui::vec2(620.0, height);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(rect);
    let plot = egui::Rect::from_min_max(
        rect.min + egui::vec2(60.0, 22.0),
        rect.max - egui::vec2(12.0, 32.0),
    );
    let font = egui::FontId::proportional(11.0);
    let ink = ui.visuals().text_color();
    let n = max.pieces.len();
    let (lo, hi) = (0..n)
        .flat_map(|k| [Some(max.bed[k]), max.level(k, min)])
        .flatten()
        .filter(|z| z.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), z| {
            (a.min(z), b.max(z))
        });
    if lo > hi {
        p.text(
            plot.center(),
            egui::Align2::CENTER_CENTER,
            "La línea queda fuera del modelo",
            font,
            theme::WARN,
        );
        return;
    }
    let step = nice_step((hi - lo).max(0.02), 4.0);
    let (bottom, top) = (
        ((lo / step).floor() - 0.5) * step,
        ((hi / step).ceil() + 0.2) * step,
    );
    let length = max.length();
    let x = |s: f64| plot.left() + (s / length) as f32 * plot.width();
    let y = |z: f64| plot.bottom() - ((z - bottom) / (top - bottom)) as f32 * plot.height();
    let text = |at, align, s: String, c| {
        p.text(at, align, s, font.clone(), c);
    };
    let digits = (-step.log10().floor()).max(0.0) as usize;
    for k in (bottom / step).ceil() as i64..=(top / step).floor() as i64 {
        let z = k as f64 * step;
        p.hline(
            plot.x_range(),
            y(z),
            Stroke::new(1.0, Color32::from_gray(60)),
        );
        text(
            egui::pos2(plot.left() - 6.0, y(z)),
            egui::Align2::RIGHT_CENTER,
            format!("{z:.digits$}"),
            theme::MUTED,
        );
    }
    let sx = nice_step(length, 8.0);
    for k in 0..=(length / sx * (1.0 + 1e-9)) as usize {
        let s = k as f64 * sx;
        text(
            egui::pos2(x(s), plot.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            format!("{}", (s * 1e6).round() / 1e6),
            theme::MUTED,
        );
    }
    let bar = |a: f64, b: f64, z0: f32, z1: f32, c| {
        // Medio píxel de más: sin rendijas entre celdas.
        let r = egui::Rect::from_min_max(egui::pos2(x(a), z1), egui::pos2(x(b) + 0.5, z0));
        p.rect_filled(r, 0.0, c);
    };
    let water = Color32::from_rgb(70, 140, 225);
    let ground = Color32::from_rgb(122, 106, 86);
    for (k, q) in max.pieces.iter().enumerate() {
        let z = max.bed[k];
        if z.is_nan() {
            continue;
        }
        if let Some((_, f)) = now
            && let Some(level) = f.level(k, min)
        {
            bar(q.from, q.to, y(z), y(level), water);
        }
        bar(q.from, q.to, plot.bottom(), y(z), ground);
        if let Some(level) = max.level(k, min) {
            let s = Stroke::new(1.5, Color32::from_rgb(160, 205, 255));
            p.hline(x(q.from)..=x(q.to), y(level), s);
        }
    }
    text(
        rect.min + egui::vec2(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        "Cota [m]".into(),
        ink,
    );
    let title = match now {
        Some((t, _)) => format!("Relleno: agua a los {:.1} min · Línea: máximo", t / MIN),
        None => "Línea: nivel máximo".into(),
    };
    text(
        egui::pos2(rect.right() - 12.0, rect.top() + 2.0),
        egui::Align2::RIGHT_TOP,
        title,
        theme::MUTED,
    );
    text(
        egui::pos2(plot.center().x, rect.bottom()),
        egui::Align2::CENTER_BOTTOM,
        "Progresiva [m]".into(),
        ink,
    );
    if let Some(h) = resp.hover_pos().filter(|h| plot.contains(*h)) {
        let s = ((h.x - plot.left()) / plot.width()) as f64 * length;
        let k = max.pieces.partition_point(|q| q.to < s).min(n - 1);
        p.vline(
            h.x,
            plot.y_range(),
            Stroke::new(1.0, Color32::from_gray(120)),
        );
        let mut t = format!("{s:.1} m");
        if max.bed[k].is_nan() {
            t += "\nFuera del cálculo o edificio";
        } else {
            t += &format!(
                "\nFondo {:.3} m\nTirante máximo {:.3} m",
                max.bed[k], max.depth[k]
            );
            if let Some((_, f)) = now {
                t += &format!("\nAhora {:.3} m a {:.2} m/s", f.depth[k], f.speed[k]);
            }
        }
        resp.on_hover_text_at_pointer(t);
    }
}

/// Nombres de las secciones en la vista 2D.
pub(crate) fn paint_labels(app: &AppState, painter: &egui::Painter, xf: &MapXform) {
    let p = &app.post;
    if p.tab != Tab::Sections {
        return;
    }
    let Some((_, Ok(cuts))) = &p.cuts else { return };
    for c in cuts {
        let at = xf.to_screen(c.section.points[0]) + egui::vec2(6.0, -6.0);
        let font = egui::FontId::proportional(13.0);
        let g = painter.layout_no_wrap(c.section.name.clone(), font, Color32::WHITE);
        let r = egui::Rect::from_min_size(at - egui::vec2(0.0, g.size().y), g.size());
        painter.rect_filled(r.expand(3.0), 2.0, Color32::from_black_alpha(190));
        painter.galley(r.min, g, Color32::WHITE);
    }
}

// ----------------------------------------------------------- comparación

/// Elige la otra corrida. Devuelve si cambió.
fn other_combo(app: &mut AppState, ui: &mut egui::Ui, run: &Run) -> bool {
    let mut items = vec![(None, "(ninguna)".to_string())];
    let runs = surface_ui::runs(app);
    items.extend(
        runs.iter()
            .enumerate()
            .filter(|(_, r)| r.dir != run.dir)
            .map(|(k, r)| (Some(k), run_label(r))),
    );
    let before = app
        .post
        .other
        .as_ref()
        .and_then(|o| runs.iter().position(|r| r.dir == *o && r.dir != run.dir));
    let mut chosen = before;
    combo(ui, "other_run", &mut chosen, &items);
    let dir = chosen.map(|k| runs[k].dir.clone());
    let changed = dir != app.post.other;
    if changed {
        app.post.other = dir;
        surface_ui::forget_difference(app);
    }
    changed
}

fn comparison(app: &mut AppState, ui: &mut egui::Ui, run: &Run) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Comparar con");
        other_combo(app, ui, run);
        if app.post.other.is_some() && ui.button("Ver diferencia en la Vista 2D").clicked() {
            surface_ui::show_difference(app);
        }
    });
    let Some(other) = app.post.other.clone() else {
        ui.label(muted("Elegí otra corrida del proyecto."));
        return;
    };
    let min = surface_ui::min_depth(app);
    let key = (run.dir.clone(), other, min);
    let known = app.post.comparison.as_ref().is_some_and(|c| c.0 == key)
        || app.post.comparison_job.as_ref().is_some_and(|c| c.0 == key);
    if !known {
        let (first, k) = (run.clone(), key.clone());
        let rx = spawn(move || {
            let go = || hs_post::compare(&first, &Run::open(&k.1)?, k.2);
            go().map_err(|e| e.to_string())
        });
        app.post.comparison_job = Some((key.clone(), rx));
    }
    let c = match &app.post.comparison {
        Some((k, r)) if *k == key => match r {
            Ok(c) => c,
            Err(e) => {
                ui.colored_label(theme::ERROR, e);
                return;
            }
        },
        _ => {
            ui.spinner();
            return;
        }
    };
    let m2 = |v: f64| format!("{v:.0} m²");
    let up_to = |area: f64, top: f64| {
        if area > 0.0 {
            format!("{}, hasta {top:.3} m", m2(area))
        } else {
            "ningún lado".into()
        }
    };
    egui::Grid::new("comparison")
        .num_columns(2)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            for (a, b) in [
                ("Con agua en ésta", m2(c.wet[0])),
                ("Con agua en la otra", m2(c.wet[1])),
                ("La otra tiene más agua en", up_to(c.deeper, c.most)),
                ("La otra tiene menos agua en", up_to(c.shallower, -c.least)),
                ("Con agua sólo en la otra", m2(c.newly_wet)),
                ("Con agua sólo en ésta", m2(c.newly_dry)),
            ] {
                ui.label(muted(a));
                ui.label(b);
                ui.end_row();
            }
        });
    ui.label(muted(format!(
        "Tirantes máximos, desde {:.1} cm de agua. Cambios de menos de 1 cm no se cuentan.",
        100.0 * min
    )));
    if c.resampled {
        ui.colored_label(
            theme::WARN,
            "Las mallas no coinciden: parte de la diferencia es de la malla.",
        );
    }
    if c.outside > 0.0 {
        ui.colored_label(
            theme::WARN,
            format!("{} de ésta no están en la otra.", m2(c.outside)),
        );
    }
}

// ----------------------------------------------------------- exportación

/// Lanza `f` en segundo plano. `f` devuelve si terminó o se canceló.
fn start(
    app: &mut AppState,
    what: &'static str,
    path: PathBuf,
    f: impl FnOnce(&Path, &Progress) -> hs_core::HsResult<bool> + Send + 'static,
) {
    let progress = Arc::new(Progress::default());
    let (p, to) = (progress.clone(), path.clone());
    let rx = spawn(move || f(&to, &p).map_err(|e| e.to_string()));
    app.post.export = Some(Export {
        what,
        progress,
        rx,
        path,
    });
}

/// Nombre de archivo a partir del modelo.
fn file_name(run: &Run, extension: &str) -> String {
    let name: String = run
        .summary
        .model
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    format!("{name}{extension}")
}

/// Dónde guardar un video: MP4 si hay ffmpeg; si no, una carpeta para los
/// cuadros.
fn video_target(run: &Run) -> Option<PathBuf> {
    if hs_report::video::encoder().is_some() {
        rfd::FileDialog::new()
            .set_title("Guardar video")
            .set_file_name(file_name(run, ".mp4"))
            .add_filter("Video MP4", &["mp4"])
            .save_file()
    } else {
        rfd::FileDialog::new()
            .set_title("Carpeta vacía para las imágenes")
            .pick_folder()
    }
}

fn export(app: &mut AppState, ui: &mut egui::Ui, run: &Run) {
    let recording = crate::view3d::recording(app);
    let free = app.post.export.is_none() && recording.is_none();
    let (mut pdf, mut csv, mut map, mut scene) = (false, false, false, false);
    egui::Grid::new("export")
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            ui.label("Informe");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label("Inundado desde");
                    unit_drag(ui, &mut app.post.wet, 0.01, " cm", 9.0, 0.1);
                    app.post.wet = app.post.wet.max(1e-3);
                    ui.checkbox(&mut app.post.with_comparison, "Comparar con");
                    other_combo(app, ui, run);
                });
                ui.add(
                    egui::TextEdit::multiline(&mut app.post.notes)
                        .hint_text("Notas para la primera página")
                        .desired_rows(2)
                        .desired_width(460.0),
                );
                let b = egui::Button::new("Guardar informe PDF…");
                pdf = ui.add_enabled(free, b).clicked();
            });
            ui.end_row();
            ui.label("Tablas");
            let b = egui::Button::new("Guardar CSV…");
            csv = ui
                .add_enabled(free, b)
                .on_hover_text("Punto y coma y coma decimal, para abrir en Excel.")
                .clicked();
            ui.end_row();
            ui.label("Video");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut app.post.rate)
                            .range(1.0..=30.0)
                            .speed(0.1)
                            .max_decimals(1),
                    );
                    ui.label("instantes guardados por segundo de video");
                });
                ui.horizontal(|ui| {
                    let b = egui::Button::new("Guardar mapa de tirantes…");
                    map = ui.add_enabled(free, b).clicked();
                    let b = egui::Button::new("Guardar Vista 3D…");
                    scene = ui
                        .add_enabled(free, b)
                        .on_hover_text(
                            "Con la cámara y las opciones actuales. Las partículas no se graban: necesitan avanzar de a poco.",
                        )
                        .clicked();
                });
            });
            ui.end_row();
        });
    let p = &app.post;
    if let Some(e) = &p.export {
        let (done, total) = (
            e.progress.done.load(Ordering::Relaxed),
            e.progress.total.load(Ordering::Relaxed),
        );
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("{}…", e.what));
            if total > 0 {
                ui.label(format!("{done} de {total}"));
                if ui.button("Cancelar").clicked() {
                    e.progress.cancel.store(true, Ordering::Relaxed);
                }
            }
        });
    }
    if let Some((done, total)) = recording {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Video de la Vista 3D… {done} de {total}"));
            if ui.button("Cancelar").clicked() {
                crate::view3d::cancel_recording(app);
            }
        });
    }
    if pdf {
        save_pdf(app, run);
    }
    if csv
        && let Some(dir) = rfd::FileDialog::new()
            .set_title("Carpeta para las tablas")
            .pick_folder()
    {
        let (run, layers) = (run.clone(), layers(app));
        start(app, "Tablas CSV", dir, move |dir, _| {
            let s = sections_of(&run, &layers).map_err(hs_core::HsError::InvalidInput)?;
            hs_post::csv::export_run(&run, &s, dir)?;
            Ok(true)
        });
    }
    if map && let Some(path) = video_target(run) {
        let (run, wet, rate) = (run.clone(), app.post.wet, app.post.rate);
        start(app, "Video", path, move |path, p| {
            hs_report::video::depth_map(&run, path, wet, rate, |done, total| {
                p.done.store(done, Ordering::Relaxed);
                p.total.store(total, Ordering::Relaxed);
                !p.cancel.load(Ordering::Relaxed)
            })
        });
    }
    if scene && let Some(path) = video_target(run) {
        let rate = app.post.rate;
        crate::view3d::start_recording(app, path, rate);
    }
}

fn save_pdf(app: &mut AppState, run: &Run) {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Guardar informe")
        .set_file_name(file_name(run, ".pdf"))
        .add_filter("PDF", &["pdf"])
        .save_file()
    else {
        return;
    };
    let (run, layers) = (run.clone(), layers(app));
    let p = &app.post;
    let (wet, notes) = (p.wet, p.notes.clone());
    let other = p.other.clone().filter(|_| p.with_comparison);
    start(app, "Informe PDF", path, move |path, _| {
        let s = sections_of(&run, &layers).map_err(hs_core::HsError::InvalidInput)?;
        let other = other.map(|o| Run::open(&o)).transpose()?;
        let o = hs_report::Options {
            wet,
            sections: &s,
            compare: other.as_ref(),
            notes,
        };
        std::fs::write(path, hs_report::pdf(&run, &o)?)?;
        Ok(true)
    });
}
