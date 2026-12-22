//! Interfaz de hidrología: materiales, tormentas, subcuencas, análisis
//! topográfico y lluvia neta.

use crate::app::{AppState, Level};
use crate::terrain_ui::{MapXform, active_raster};
use crate::theme;
use crate::vector_ui::push_segment;
use eframe::egui::{self, Color32, ColorImage, RichText, Stroke, TextureHandle, TextureOptions};
use hs_gis::{Crs, Raster};
use hs_hydrology::excess::{ExcessBalance, subcatchment_excess};
use hs_hydrology::reference::{
    DEPRESSION_SOURCE, DEPRESSION_STORAGE, OVERLAND_N, OVERLAND_N_SOURCE, SOIL_SOURCE, SOILS,
};
use hs_hydrology::storm::{
    Idf, SeriesKind, alternating_blocks, parse_idf_table, parse_series, uniform,
};
use hs_model::hydrology::{
    Cover, Hyetograph, InfiltrationModel, MM, MM_H, Material, Storm, Subcatchment,
};
use hs_model::last_number;
use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
use hs_terrain::hydro::{Basins, FlowAnalysis, Polygon, analyze, basin_polygons};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use uuid::Uuid;

/// Lado máximo de la textura superpuesta en la vista 2D.
const MAX_TEX: usize = 2048;
/// Por encima de esta cantidad no se crean subcuencas (umbral mal elegido).
const MAX_BASINS: usize = 2000;
const DAY: f64 = 86_400.0;
const HOUR: f64 = 3600.0;
/// Etiqueta obligatoria del análisis estático (ARCHITECTURE §5.1).
const STATIC_LABEL: &str = "Análisis topográfico, no hidráulico";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Section {
    #[default]
    Materials,
    Storms,
    Subcatchments,
    Terrain,
    Excess,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    BlocksFormula,
    BlocksTable,
    Uniform,
    File,
}

impl Method {
    const ALL: [Self; 4] = [
        Self::BlocksFormula,
        Self::BlocksTable,
        Self::Uniform,
        Self::File,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::BlocksFormula => "Bloques alternos (IDF por fórmula)",
            Self::BlocksTable => "Bloques alternos (IDF por tabla)",
            Self::Uniform => "Uniforme",
            Self::File => "Archivo",
        }
    }
}

fn kind_label(k: SeriesKind) -> &'static str {
    match k {
        SeriesKind::IntensityMmH => "Intensidad [mm/h]",
        SeriesKind::IncrementalMm => "Incremental [mm]",
        SeriesKind::CumulativeMm => "Acumulada [mm]",
    }
}

/// Formulario para crear una tormenta. Los parámetros IDF arrancan vacíos:
/// los aporta el usuario.
struct StormForm {
    name: String,
    method: Method,
    a: f64,
    m: f64,
    c: f64,
    n: f64,
    table: String,
    source: String,
    t_years: f64,
    duration_min: f64,
    step_min: f64,
    peak: f64,
    depth_mm: f64,
    kind: SeriesKind,
    error: Option<String>,
}

impl Default for StormForm {
    fn default() -> Self {
        Self {
            name: String::new(),
            method: Method::BlocksFormula,
            a: 0.0,
            m: 0.0,
            c: 0.0,
            n: 0.0,
            table: String::new(),
            source: String::new(),
            t_years: 10.0,
            duration_min: 60.0,
            step_min: 5.0,
            peak: 0.5,
            depth_mm: 0.0,
            kind: SeriesKind::IntensityMmH,
            error: None,
        }
    }
}

struct Analysis {
    terrain: Uuid,
    raster: Arc<Raster>,
    flow: Arc<FlowAnalysis>,
}

struct BasinSet {
    basins: Basins,
    polygons: Vec<Vec<Polygon>>,
    min_area_m2: f64,
}

enum Job {
    Flow(Box<Analysis>),
    Basins(Uuid, Box<BasinSet>),
    Failed(String),
}

/// Lluvia neta calculada y las entradas con que se calculó.
struct ExcessResult {
    storm: Storm,
    materials: Vec<Material>,
    subcatchments: Vec<Subcatchment>,
    dt: f64,
    rows: Vec<Result<ExcessBalance, String>>,
}

pub(crate) struct HydroUi {
    section: Section,
    material: usize,
    storm: usize,
    form: StormForm,
    cover_material: Option<Uuid>,
    jobs: Vec<Receiver<Job>>,
    analysis: Option<Analysis>,
    basins: Option<BasinSet>,
    min_area_ha: f64,
    show_depressions: bool,
    show_streams: bool,
    show_spread: bool,
    show_basins: bool,
    /// Textura y el umbral de cauce con que se generó.
    tex: Option<(TextureHandle, f64)>,
    dt_s: f64,
    excess: Option<ExcessResult>,
}

impl Default for HydroUi {
    fn default() -> Self {
        Self {
            section: Section::default(),
            material: 0,
            storm: 0,
            form: StormForm::default(),
            cover_material: None,
            jobs: Vec::new(),
            analysis: None,
            basins: None,
            min_area_ha: 1.0,
            show_depressions: true,
            show_streams: true,
            show_spread: false,
            show_basins: true,
            tex: None,
            dt_s: 60.0,
            excess: None,
        }
    }
}

pub(crate) fn busy(app: &AppState) -> bool {
    !app.hydro.jobs.is_empty()
}

pub(crate) fn poll(app: &mut AppState) {
    let mut done = Vec::new();
    app.hydro.jobs.retain(|rx| match rx.try_recv() {
        Ok(j) => {
            done.push(j);
            false
        }
        Err(TryRecvError::Empty) => true,
        Err(TryRecvError::Disconnected) => {
            done.push(Job::Failed("el análisis se interrumpió".into()));
            false
        }
    });
    for j in done {
        match j {
            Job::Flow(a) => {
                app.push_log(
                    Level::Info,
                    format!(
                        "{STATIC_LABEL}: {} depresiones cerradas",
                        a.flow.depressions.len()
                    ),
                );
                app.hydro.analysis = Some(*a);
                app.hydro.basins = None;
                app.hydro.tex = None;
            }
            Job::Basins(id, b) => {
                // Descarta cuencas de un terreno que ya no es el analizado.
                if app.hydro.analysis.as_ref().is_some_and(|a| a.terrain == id) {
                    app.push_log(
                        Level::Info,
                        format!("{} cuencas delimitadas (D8)", b.basins.basins.len()),
                    );
                    app.hydro.basins = Some(*b);
                }
            }
            Job::Failed(e) => app.push_log(Level::Error, format!("Análisis del terreno: {e}")),
        }
    }
}

/// Direcciones de drenaje del terreno `id`, si ya se analizó.
pub(crate) fn flow(app: &AppState, id: Uuid) -> Option<Arc<FlowAnalysis>> {
    let a = app.hydro.analysis.as_ref().filter(|a| a.terrain == id)?;
    Some(a.flow.clone())
}

/// El terreno se quitó del proyecto: su análisis también.
pub(crate) fn forget_terrain(app: &mut AppState, id: Uuid) {
    let h = &mut app.hydro;
    if h.analysis.as_ref().is_some_and(|a| a.terrain == id) {
        (h.analysis, h.basins, h.tex) = (None, None, None);
    }
}

fn spawn(app: &mut AppState, f: impl FnOnce() -> Job + Send + 'static) {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    app.hydro.jobs.push(rx);
}

pub(crate) fn dirty(app: &mut AppState) {
    if let Some(o) = app.open.as_mut() {
        o.dirty = true;
    }
}

pub(crate) fn muted(s: impl Into<String>) -> RichText {
    RichText::new(s).color(theme::MUTED)
}

/// Campo numérico que edita un valor SI mostrándolo en otra unidad.
pub(crate) fn unit_drag(
    ui: &mut egui::Ui,
    v: &mut f64,
    unit: f64,
    suffix: &str,
    max: f64,
    speed: f64,
) -> bool {
    let mut x = *v / unit;
    let r = ui.add(
        egui::DragValue::new(&mut x)
            .range(0.0..=max)
            .speed(speed)
            .max_decimals(4)
            .suffix(suffix),
    );
    if r.changed() {
        *v = x * unit;
    }
    r.changed()
}

pub(crate) fn panel(app: &mut AppState, ui: &mut egui::Ui) {
    if app.open.is_none() {
        ui.label(muted("Sin proyecto abierto."));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for (s, t) in [
            (Section::Materials, "Materiales"),
            (Section::Storms, "Tormentas"),
            (Section::Terrain, "Análisis del terreno"),
            (Section::Subcatchments, "Subcuencas"),
            (Section::Excess, "Lluvia neta"),
        ] {
            ui.selectable_value(&mut app.hydro.section, s, t);
        }
    });
    ui.separator();
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .id_salt("hydro_scroll")
        .show(ui, |ui| match app.hydro.section {
            Section::Materials => materials(app, ui),
            Section::Storms => storms(app, ui),
            Section::Subcatchments => subcatchments(app, ui),
            Section::Terrain => terrain(app, ui),
            Section::Excess => excess(app, ui),
        });
}

// ---------------------------------------------------------- materiales

fn cite(source: &mut String, s: &str) {
    if !source.contains(s) {
        if !source.trim().is_empty() {
            source.push_str("; ");
        }
        source.push_str(s);
    }
}

fn materials(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(o) = app.open.as_mut() else { return };
    let sel = &mut app.hydro.material;
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (i, m) in o.project.materials.iter().enumerate() {
            ui.selectable_value(sel, i, &m.name);
        }
        if ui.button("+ Agregar material").clicked() {
            let n = last_number("Material ", o.project.materials.iter().map(|m| &m.name));
            o.project.materials.push(Material {
                id: Uuid::new_v4(),
                name: format!("Material {}", n + 1),
                manning_n: 0.0,
                depression_m: 0.0,
                infiltration: InfiltrationModel::Impervious,
                source: String::new(),
            });
            *sel = o.project.materials.len() - 1;
            changed = true;
        }
    });
    *sel = (*sel).min(o.project.materials.len().saturating_sub(1));
    let users = (o.project.materials.get(*sel)).map_or(Vec::new(), |m| o.project.users(m.id));
    let Some(m) = o.project.materials.get_mut(*sel) else {
        ui.label(muted(
            "Sin materiales. Cada uno reúne rugosidad, almacenamiento e infiltración.",
        ));
        return;
    };
    ui.add_space(6.0);
    egui::Grid::new("material")
        .num_columns(3)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Nombre");
            changed |= ui
                .add_sized([320.0, 20.0], egui::TextEdit::singleline(&mut m.name))
                .changed();
            ui.end_row();
            ui.label("Manning n");
            changed |= unit_drag(ui, &mut m.manning_n, 1.0, "", 2.0, 0.001);
            ui.menu_button("Tabla…", |ui| {
                for (name, n) in OVERLAND_N {
                    if ui.button(format!("{name}: {n}")).clicked() {
                        m.manning_n = *n;
                        cite(&mut m.source, OVERLAND_N_SOURCE);
                        changed = true;
                    }
                }
            });
            ui.end_row();
            ui.label("Almacenamiento en depresiones");
            changed |= unit_drag(ui, &mut m.depression_m, MM, " mm", 1000.0, 0.05);
            ui.menu_button("Tabla…", |ui| {
                for (name, lo, hi) in DEPRESSION_STORAGE {
                    if ui.button(format!("{name}: {lo:.2}–{hi:.2} mm")).clicked() {
                        m.depression_m = 0.5 * (lo + hi) * MM;
                        cite(&mut m.source, DEPRESSION_SOURCE);
                        changed = true;
                    }
                }
            });
            ui.end_row();
            ui.label("Infiltración");
            egui::ComboBox::from_id_salt("inf_model")
                .selected_text(m.infiltration.label())
                .show_ui(ui, |ui| {
                    // Parámetros en cero: hay que completarlos.
                    for model in [
                        InfiltrationModel::Impervious,
                        InfiltrationModel::Constant { rate_m_s: 0.0 },
                        InfiltrationModel::Horton {
                            f0_m_s: 0.0,
                            fmin_m_s: 0.0,
                            decay_1_s: 0.0,
                            dry_time_s: 7.0 * DAY,
                            max_total_m: None,
                        },
                        InfiltrationModel::GreenAmpt {
                            suction_m: 0.0,
                            ks_m_s: 0.0,
                            deficit: 0.0,
                        },
                        InfiltrationModel::CurveNumber {
                            cn: 0.0,
                            dry_time_s: 7.0 * DAY,
                        },
                    ] {
                        let same = model.label() == m.infiltration.label();
                        if ui.selectable_label(same, model.label()).clicked() && !same {
                            m.infiltration = model;
                            changed = true;
                        }
                    }
                });
            ui.end_row();
            changed |= infiltration(ui, m);
            ui.label("Fuente");
            changed |= ui
                .add_sized(
                    [320.0, 38.0],
                    egui::TextEdit::multiline(&mut m.source).desired_rows(2),
                )
                .changed();
            ui.end_row();
        });
    if m.source.trim().is_empty() {
        ui.colored_label(theme::WARN, "Valores sin fuente documentada.");
    }
    if let Err(e) = m.validate() {
        ui.colored_label(theme::ERROR, format!("Incompleto: {e}"));
    }
    if matches!(m.infiltration, InfiltrationModel::CurveNumber { .. }) {
        ui.label(muted(
            "CN como en SWMM: sin abstracción inicial propia; la representa el almacenamiento en depresiones.",
        ));
    }
    ui.add_space(6.0);
    let r = ui.add_enabled(users.is_empty(), egui::Button::new("Eliminar material"));
    let r = r.on_disabled_hover_text(format!("En uso por: {}", users.join(", ")));
    if r.clicked() {
        let i = *sel;
        o.project.materials.remove(i);
        *sel = i.saturating_sub(1);
        changed = true;
    }
    if changed {
        dirty(app);
    }
}

fn infiltration(ui: &mut egui::Ui, m: &mut Material) -> bool {
    let mut ch = false;
    match &mut m.infiltration {
        InfiltrationModel::Impervious => {}
        InfiltrationModel::Constant { rate_m_s } => {
            ui.label("Tasa");
            ch |= unit_drag(ui, rate_m_s, MM_H, " mm/h", 5000.0, 0.1);
            ui.end_row();
        }
        InfiltrationModel::Horton {
            f0_m_s,
            fmin_m_s,
            decay_1_s,
            dry_time_s,
            max_total_m,
        } => {
            ui.label("f0 (inicial)");
            ch |= unit_drag(ui, f0_m_s, MM_H, " mm/h", 5000.0, 0.1);
            ui.end_row();
            ui.label("fmin (final)");
            ch |= unit_drag(ui, fmin_m_s, MM_H, " mm/h", 5000.0, 0.1);
            ui.end_row();
            ui.label("Decaimiento k");
            ch |= unit_drag(ui, decay_1_s, 1.0 / HOUR, " 1/h", 1000.0, 0.05);
            ui.end_row();
            ui.label("Tiempo de secado");
            ch |= unit_drag(ui, dry_time_s, DAY, " d", 365.0, 0.1);
            ui.end_row();
            ui.label("Máximo total");
            ui.horizontal(|ui| {
                let mut on = max_total_m.is_some();
                if ui.checkbox(&mut on, "").changed() {
                    *max_total_m = on.then_some(0.1);
                    ch = true;
                }
                match max_total_m {
                    Some(v) => ch |= unit_drag(ui, v, MM, " mm", 100_000.0, 1.0),
                    None => {
                        ui.label(muted("sin límite"));
                    }
                }
            });
            ui.end_row();
        }
        InfiltrationModel::GreenAmpt {
            suction_m,
            ks_m_s,
            deficit,
        } => {
            ui.label("Succión");
            ch |= unit_drag(ui, suction_m, MM, " mm", 5000.0, 1.0);
            ui.end_row();
            ui.label("Ks");
            ch |= unit_drag(ui, ks_m_s, MM_H, " mm/h", 5000.0, 0.1);
            ui.end_row();
            ui.label("Déficit inicial");
            ch |= unit_drag(ui, deficit, 1.0, "", 1.0, 0.005);
            ui.end_row();
        }
        InfiltrationModel::CurveNumber { cn, dry_time_s } => {
            ui.label("CN");
            ch |= unit_drag(ui, cn, 1.0, "", 99.0, 0.5);
            ui.end_row();
            ui.label("Tiempo de secado");
            ch |= unit_drag(ui, dry_time_s, DAY, " d", 365.0, 0.1);
            ui.end_row();
        }
    }
    if matches!(m.infiltration, InfiltrationModel::GreenAmpt { .. }) {
        ui.label("");
        ui.menu_button("Suelo típico…", |ui| {
            for s in SOILS {
                if ui.button(s.name).clicked() {
                    m.infiltration = s.green_ampt();
                    cite(&mut m.source, SOIL_SOURCE);
                    ch = true;
                }
            }
        });
        ui.end_row();
    }
    ch
}

// ----------------------------------------------------------- tormentas

fn storms(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(o) = app.open.as_mut() else { return };
    let mut changed = false;
    let sel = &mut app.hydro.storm;
    ui.horizontal_wrapped(|ui| {
        for (i, s) in o.project.storms.iter().enumerate() {
            ui.selectable_value(sel, i, &s.name);
        }
    });
    *sel = (*sel).min(o.project.storms.len().saturating_sub(1));
    let mut remove = false;
    let users = (o.project.storms.get(*sel)).map_or(Vec::new(), |s| o.project.users(s.id));
    if let Some(s) = o.project.storms.get_mut(*sel) {
        ui.horizontal(|ui| {
            ui.label("Nombre");
            changed |= ui.text_edit_singleline(&mut s.name).changed();
            remove = ui
                .add_enabled(users.is_empty(), egui::Button::new("Eliminar tormenta"))
                .on_disabled_hover_text(format!("En uso por: {}", users.join(", ")))
                .clicked();
        });
        let h = &s.hyetograph;
        ui.label(format!(
            "Lámina {:.2} mm · duración {:.0} min · pico {:.1} mm/h",
            h.total_depth_m() / MM,
            h.duration_s() / 60.0,
            h.peak_m_s() / MM_H
        ));
        ui.label(muted(&s.description));
        plot(ui, h);
    } else {
        ui.label(muted("Sin tormentas."));
    }
    if remove {
        let i = *sel;
        o.project.storms.remove(i);
        *sel = i.saturating_sub(1);
        changed = true;
    }
    ui.separator();
    ui.label(RichText::new("Nueva tormenta").strong());
    let made = storm_form(&mut app.hydro.form, ui);
    if let Some((hyetograph, description)) = made {
        let last = last_number("Tormenta ", o.project.storms.iter().map(|s| &s.name));
        let name = match app.hydro.form.name.trim() {
            "" => format!("Tormenta {}", last + 1),
            s => s.to_string(),
        };
        o.project.storms.push(Storm {
            id: Uuid::new_v4(),
            name,
            hyetograph,
            description,
        });
        app.hydro.storm = o.project.storms.len() - 1;
        app.hydro.form.name.clear();
        changed = true;
    }
    if changed {
        dirty(app);
    }
}

/// Dibuja el formulario; devuelve el hietograma y su descripción al crear.
fn storm_form(f: &mut StormForm, ui: &mut egui::Ui) -> Option<(Hyetograph, String)> {
    let num = |ui: &mut egui::Ui, v: &mut f64, max: f64, speed: f64, suffix: &str| {
        ui.add(
            egui::DragValue::new(v)
                .range(0.0..=max)
                .speed(speed)
                .suffix(suffix),
        );
    };
    let blocks = matches!(f.method, Method::BlocksFormula | Method::BlocksTable);
    egui::Grid::new("storm_form")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Nombre");
            ui.add_sized([320.0, 20.0], egui::TextEdit::singleline(&mut f.name));
            ui.end_row();
            ui.label("Método");
            egui::ComboBox::from_id_salt("storm_method")
                .selected_text(f.method.label())
                .show_ui(ui, |ui| {
                    for m in Method::ALL {
                        ui.selectable_value(&mut f.method, m, m.label());
                    }
                });
            ui.end_row();
            match f.method {
                Method::BlocksFormula => {
                    ui.label("i = a·T^m / (d + c)^n");
                    ui.horizontal(|ui| {
                        for (l, v, max, sp) in [
                            ("a", &mut f.a, 1e6, 1.0),
                            ("m", &mut f.m, 5.0, 0.005),
                            ("c", &mut f.c, 1e4, 0.1),
                            ("n", &mut f.n, 5.0, 0.005),
                        ] {
                            ui.label(l);
                            num(ui, v, max, sp, "");
                        }
                    });
                    ui.end_row();
                    ui.label("");
                    ui.label(muted("i en mm/h, d en min, T en años"));
                    ui.end_row();
                    ui.label("Recurrencia T");
                    num(ui, &mut f.t_years, 10_000.0, 0.5, " años");
                    ui.end_row();
                }
                Method::BlocksTable => {
                    ui.label("Tabla IDF");
                    ui.add_sized(
                        [320.0, 74.0],
                        egui::TextEdit::multiline(&mut f.table)
                            .hint_text("duración [min]; intensidad [mm/h]\n5; …\n10; …")
                            .desired_rows(4),
                    );
                    ui.end_row();
                    ui.label("Recurrencia de la tabla");
                    num(ui, &mut f.t_years, 10_000.0, 0.5, " años");
                    ui.end_row();
                }
                Method::Uniform => {
                    ui.label("Lámina total");
                    num(ui, &mut f.depth_mm, 5000.0, 0.5, " mm");
                    ui.end_row();
                }
                Method::File => {
                    ui.label("Segunda columna");
                    egui::ComboBox::from_id_salt("series_kind")
                        .selected_text(kind_label(f.kind))
                        .show_ui(ui, |ui| {
                            for k in [
                                SeriesKind::IntensityMmH,
                                SeriesKind::IncrementalMm,
                                SeriesKind::CumulativeMm,
                            ] {
                                ui.selectable_value(&mut f.kind, k, kind_label(k));
                            }
                        });
                    ui.end_row();
                    ui.label("");
                    ui.label(muted("Una fila por instante: tiempo [min]; valor"));
                    ui.end_row();
                }
            }
            if f.method != Method::File {
                ui.label("Duración");
                num(ui, &mut f.duration_min, 1e5, 1.0, " min");
                ui.end_row();
            }
            if blocks {
                ui.label("Intervalo");
                num(ui, &mut f.step_min, 1440.0, 0.5, " min");
                ui.end_row();
                ui.label("Posición del pico");
                num(ui, &mut f.peak, 1.0, 0.01, "");
                ui.end_row();
            }
            ui.label("Fuente");
            ui.add_sized([320.0, 20.0], egui::TextEdit::singleline(&mut f.source));
            ui.end_row();
        });
    if f.source.trim().is_empty() {
        ui.colored_label(theme::WARN, "Sin fuente: quedará anotado en la tormenta.");
    }
    let mut out = None;
    let button = if f.method == Method::File {
        "Elegir archivo…"
    } else {
        "Crear tormenta"
    };
    if ui.button(button).clicked() {
        match build_storm(f) {
            Ok(Some(s)) => {
                f.error = None;
                out = Some(s);
            }
            Ok(None) => {}
            Err(e) => f.error = Some(e),
        }
    }
    if let Some(e) = &f.error {
        ui.colored_label(theme::ERROR, e);
    }
    out
}

/// `Ok(None)` si se canceló la elección de archivo.
fn build_storm(f: &StormForm) -> Result<Option<(Hyetograph, String)>, String> {
    let source = match f.source.trim() {
        "" => "sin documentar",
        s => s,
    };
    let blocks = |idf: &Idf| {
        alternating_blocks(idf, f.t_years, f.duration_min, f.step_min, f.peak)
            .map_err(|e| e.to_string())
    };
    let common = format!(
        "T = {} años, duración {} min, intervalo {} min, pico en {:.2}",
        f.t_years, f.duration_min, f.step_min, f.peak
    );
    let (h, d) = match f.method {
        Method::BlocksFormula => {
            let idf = Idf::Formula {
                a: f.a,
                m: f.m,
                c: f.c,
                n: f.n,
            };
            (
                blocks(&idf)?,
                format!(
                    "Bloques alternos, i = {}·T^{}/(d+{})^{} mm/h, {common}",
                    f.a, f.m, f.c, f.n
                ),
            )
        }
        Method::BlocksTable => {
            let idf = parse_idf_table(&f.table).map_err(|e| e.to_string())?;
            let rows = f.table.split_whitespace().collect::<Vec<_>>().join(" ");
            (
                blocks(&idf)?,
                format!("Bloques alternos, IDF por tabla ({rows}), {common}"),
            )
        }
        Method::Uniform => (
            uniform(f.depth_mm, f.duration_min).map_err(|e| e.to_string())?,
            format!("Uniforme, {} mm en {} min", f.depth_mm, f.duration_min),
        ),
        Method::File => {
            let Some(p) = rfd::FileDialog::new()
                .set_title("Serie de lluvia")
                .add_filter("Texto", &["csv", "txt", "dat"])
                .pick_file()
            else {
                return Ok(None);
            };
            let t = hs_simulation::inp::read_text(&p).map_err(|e| e.to_string())?;
            (
                parse_series(&t, f.kind).map_err(|e| e.to_string())?,
                format!("Archivo {}, {}", p.display(), kind_label(f.kind)),
            )
        }
    };
    if h.total_depth_m() <= 0.0 {
        return Err("la tormenta no tiene lluvia".into());
    }
    Ok(Some((h, format!("{d}. Fuente: {source}"))))
}

/// Paso "redondo" (1, 2 o 5 ×10ⁿ) para unas `n` divisiones.
pub(crate) fn nice_step(max: f64, n: f64) -> f64 {
    let raw = max / n;
    let mag = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|k| k * mag)
        .find(|s| *s >= raw)
        .unwrap_or(10.0 * mag)
}

/// Hietograma en barras; el valor de cada intervalo aparece al pasar el cursor.
fn plot(ui: &mut egui::Ui, h: &Hyetograph) {
    let size = egui::vec2(ui.available_width().clamp(280.0, 760.0), 190.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(rect);
    let plot = egui::Rect::from_min_max(
        rect.min + egui::vec2(44.0, 20.0),
        rect.max - egui::vec2(12.0, 34.0),
    );
    let (t_end, i_max) = (h.duration_s() / 60.0, h.peak_m_s() / MM_H);
    if t_end <= 0.0 || i_max <= 0.0 {
        return;
    }
    let font = egui::FontId::proportional(11.0);
    let ink = ui.visuals().text_color();
    let sy = nice_step(i_max, 4.0);
    let top = (i_max / sy).ceil() * sy;
    let x = |t: f64| plot.left() + (t / t_end) as f32 * plot.width();
    let y = |i: f64| plot.bottom() - (i / top) as f32 * plot.height();
    let text = |at, align, s: String, col| {
        p.text(at, align, s, font.clone(), col);
    };
    text(
        rect.min + egui::vec2(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        "Intensidad [mm/h]".into(),
        ink,
    );
    for k in 0..=(top / sy).round() as usize {
        let v = k as f64 * sy;
        p.hline(
            plot.x_range(),
            y(v),
            Stroke::new(1.0, Color32::from_gray(60)),
        );
        text(
            egui::pos2(plot.left() - 6.0, y(v)),
            egui::Align2::RIGHT_CENTER,
            format!("{}", (v * 1e6).round() / 1e6),
            theme::MUTED,
        );
    }
    let st = nice_step(t_end, 8.0);
    let mut t = 0.0;
    while t <= t_end * (1.0 + 1e-9) {
        text(
            egui::pos2(x(t), plot.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            format!("{}", (t * 1e6).round() / 1e6),
            theme::MUTED,
        );
        t += st;
    }
    text(
        egui::pos2(plot.center().x, rect.bottom() - 2.0),
        egui::Align2::CENTER_BOTTOM,
        "Tiempo [min]".into(),
        ink,
    );
    let hover = resp.hover_pos().filter(|q| plot.x_range().contains(q.x));
    let mut tip = None;
    for (w, i) in h.edges_s.windows(2).zip(&h.intensity_m_s) {
        let (a, b) = (x(w[0] / 60.0), x(w[1] / 60.0));
        // Separación de 2 px entre barras cuando hay lugar.
        let gap = if b - a > 6.0 { 1.0 } else { 0.0 };
        let hot = hover.is_some_and(|q| q.x >= a && q.x < b);
        let i = i / MM_H;
        p.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(a + gap, y(i)),
                egui::pos2(b - gap, plot.bottom()),
            ),
            0.0,
            if hot {
                theme::ACCENT.gamma_multiply(1.35)
            } else {
                theme::ACCENT
            },
        );
        if hot {
            tip = Some(format!(
                "{:.1}–{:.1} min\n{i:.2} mm/h · {:.2} mm",
                w[0] / 60.0,
                w[1] / 60.0,
                i * (w[1] - w[0]) / HOUR
            ));
        }
    }
    if let Some(s) = tip {
        resp.on_hover_text_at_pointer(s);
    }
}

// ---------------------------------------------------------- subcuencas

/// Selector del material con que se crean subcuencas nuevas.
fn cover_picker(app: &mut AppState, ui: &mut egui::Ui) -> Option<Uuid> {
    let ms = app.open.as_ref().map_or(&[][..], |o| &o.project.materials);
    if ms.is_empty() {
        ui.colored_label(theme::WARN, "Primero agregá un material.");
        return None;
    }
    let cur = app
        .hydro
        .cover_material
        .filter(|id| ms.iter().any(|m| m.id == *id))
        .unwrap_or(ms[0].id);
    let mut id = cur;
    ui.horizontal(|ui| {
        ui.label("Cobertura inicial");
        material_combo(ui, "new_cover", ms, &mut id);
    });
    app.hydro.cover_material = Some(id);
    Some(id)
}

pub(crate) fn material_combo(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    ms: &[Material],
    id: &mut Uuid,
) -> bool {
    let before = *id;
    let name = ms.iter().find(|m| m.id == *id).map_or("?", |m| &m.name);
    egui::ComboBox::from_id_salt(salt)
        .selected_text(name)
        .show_ui(ui, |ui| {
            for m in ms {
                ui.selectable_value(id, m.id, &m.name);
            }
        });
    *id != before
}

fn full_cover(material: Uuid) -> Vec<Cover> {
    vec![Cover {
        material,
        fraction: 1.0,
    }]
}

fn subcatchments(app: &mut AppState, ui: &mut egui::Ui) {
    let cover = cover_picker(app, ui);
    let polys = crate::vector_ui::selected_polygons(app);
    let mut add: Vec<Subcatchment> = Vec::new();
    let mut warn = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(cover.is_some(), egui::Button::new("+ Por área"))
            .clicked()
            && let Some(m) = cover
        {
            add.push(Subcatchment {
                id: Uuid::new_v4(),
                name: String::new(),
                area_m2: 10_000.0,
                cover: full_cover(m),
                origin: "Área ingresada".into(),
            });
        }
        let r = ui.add_enabled(
            cover.is_some() && !polys.items.is_empty(),
            egui::Button::new(format!(
                "+ Desde polígonos seleccionados ({})",
                polys.items.len()
            )),
        );
        if r.on_disabled_hover_text("Seleccioná polígonos en la vista 2D.")
            .clicked()
            && let Some(m) = cover
        {
            let metric =
                Crs::from_user_input(&polys.crs_wkt).is_ok_and(|c| c.is_metric_projected());
            if metric {
                add.extend(polys.items.iter().map(|(id, area)| Subcatchment {
                    id: Uuid::new_v4(),
                    name: String::new(),
                    area_m2: *area,
                    cover: full_cover(m),
                    origin: format!("Polígono {id} de '{}'", polys.layer),
                }));
            } else {
                warn = Some(
                    "La capa no está en un CRS proyectado en metros: no se puede medir el área.",
                );
            }
        }
    });
    if let Some(w) = warn {
        app.push_log(Level::Warn, w);
    }
    ui.label(muted(
        "Automáticas: Análisis del terreno > Delimitar cuencas. El área es una copia: no sigue cambios posteriores del polígono.",
    ));
    ui.separator();
    let Some(o) = app.open.as_mut() else { return };
    let ms = &o.project.materials;
    let mut changed = !add.is_empty();
    let base = last_number("S", o.project.subcatchments.iter().map(|s| &s.name));
    for (k, mut s) in add.into_iter().enumerate() {
        s.name = format!("S{}", base + k + 1);
        o.project.subcatchments.push(s);
    }
    let mut remove = None;
    egui::Grid::new("subs")
        .num_columns(5)
        .striped(true)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            for t in ["Nombre", "Área", "Cobertura", "Origen", ""] {
                ui.label(RichText::new(t).strong());
            }
            ui.end_row();
            for (k, s) in o.project.subcatchments.iter_mut().enumerate() {
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut s.name).desired_width(90.0))
                    .changed();
                if unit_drag(ui, &mut s.area_m2, 10_000.0, " ha", 1e7, 0.01) {
                    s.origin = "Área ingresada".into();
                    changed = true;
                }
                ui.vertical(|ui| changed |= cover_editor(ui, k, s, ms));
                ui.label(muted(&s.origin));
                if ui.button("Eliminar").clicked() {
                    remove = Some(k);
                }
                ui.end_row();
            }
        });
    if let Some(k) = remove {
        o.project.subcatchments.remove(k);
        changed = true;
    }
    if changed {
        dirty(app);
    }
}

fn cover_editor(ui: &mut egui::Ui, k: usize, s: &mut Subcatchment, ms: &[Material]) -> bool {
    let mut ch = false;
    let mut remove = None;
    let n = s.cover.len();
    for (j, c) in s.cover.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ch |= material_combo(ui, ("cover", k, j), ms, &mut c.material);
            ch |= unit_drag(ui, &mut c.fraction, 0.01, " %", 100.0, 0.5);
            if n > 1 && ui.small_button("×").clicked() {
                remove = Some(j);
            }
        });
    }
    if let Some(j) = remove {
        s.cover.remove(j);
        ch = true;
    }
    let sum: f64 = s.cover.iter().map(|c| c.fraction).sum();
    ui.horizontal(|ui| {
        if let Some(m) = ms
            .iter()
            .find(|m| !s.cover.iter().any(|c| c.material == m.id))
            && ui.small_button("+ material").clicked()
        {
            s.cover.push(Cover {
                material: m.id,
                fraction: (1.0 - sum).max(0.0),
            });
            ch = true;
        }
        if (sum - 1.0).abs() > 1e-6 {
            ui.colored_label(theme::ERROR, format!("suma {:.1} %", sum * 100.0));
        }
    });
    ch
}

// ------------------------------------------------ análisis del terreno

fn terrain(app: &mut AppState, ui: &mut egui::Ui) {
    ui.colored_label(
        theme::WARN,
        format!("{STATIC_LABEL}: sin caudales, velocidades ni tiempos."),
    );
    let active = active_raster(app);
    let working = busy(app);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                active.is_some() && !working,
                egui::Button::new("Analizar terreno activo"),
            )
            .clicked()
            && let Some((id, r)) = active.clone()
        {
            spawn(app, move || match analyze(&r) {
                Ok(f) => Job::Flow(Box::new(Analysis {
                    terrain: id,
                    raster: r,
                    flow: Arc::new(f),
                })),
                Err(e) => Job::Failed(e.to_string()),
            });
        }
        if working {
            ui.spinner();
        }
        if active.is_none() {
            ui.label(muted("No hay un terreno activo."));
        }
    });
    let Some(a) = &app.hydro.analysis else { return };
    let name = app
        .open
        .as_ref()
        .and_then(|o| o.project.terrains.iter().find(|t| t.id == a.terrain))
        .map_or("?", |t| t.name.as_str());
    ui.label(format!("Terreno analizado: {name}"));
    if app.terrain.active != Some(a.terrain) {
        ui.colored_label(
            theme::WARN,
            "No es el terreno activo: el resultado no se dibuja en la vista 2D.",
        );
    }
    let (id, raster, flow) = (a.terrain, a.raster.clone(), a.flow.clone());

    ui.separator();
    ui.label(RichText::new("Capas en la vista 2D").strong());
    let h = &mut app.hydro;
    let mut redraw = ui
        .checkbox(
            &mut h.show_depressions,
            "Depresiones (más oscuro = más profundo)",
        )
        .changed();
    redraw |= ui
        .checkbox(&mut h.show_streams, "Líneas de drenaje (D8)")
        .changed();
    redraw |= ui
        .checkbox(
            &mut h.show_spread,
            "Área que aporta a cada celda (D∞, escala logarítmica)",
        )
        .changed();
    ui.checkbox(&mut h.show_basins, "Límites de cuenca");
    ui.horizontal(|ui| {
        ui.label("Área mínima de aporte");
        ui.add(
            egui::DragValue::new(&mut h.min_area_ha)
                .range(1e-4..=1e6)
                .speed(0.01)
                .suffix(" ha"),
        );
    });
    if redraw {
        h.tex = None;
    }
    let min_area = h.min_area_ha * 10_000.0;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!working, egui::Button::new("Delimitar cuencas"))
            .clicked()
        {
            let (r, f) = (raster.clone(), flow.clone());
            spawn(app, move || match f.delineate(&r, min_area) {
                Ok(b) if b.basins.len() > MAX_BASINS => Job::Failed(format!(
                    "{} cuencas: subí el área mínima (máximo {MAX_BASINS})",
                    b.basins.len()
                )),
                Ok(b) => Job::Basins(
                    id,
                    Box::new(BasinSet {
                        polygons: basin_polygons(&r, &b),
                        basins: b,
                        min_area_m2: min_area,
                    }),
                ),
                Err(e) => Job::Failed(e.to_string()),
            });
        }
    });
    if let Some(b) = &app.hydro.basins {
        let area: f64 = b.basins.basins.iter().map(|b| b.area_m2).sum();
        ui.label(format!(
            "{} cuencas, {:.2} ha; {:.2} ha drenan fuera del terreno sin formar cauce.",
            b.basins.basins.len(),
            area / 1e4,
            b.basins.unassigned_m2 / 1e4
        ));
        if b.min_area_m2 != min_area {
            ui.colored_label(theme::WARN, "Delimitadas con otra área mínima.");
        }
        let n = b.basins.basins.len();
        let cover = cover_picker(app, ui);
        if ui
            .add_enabled(
                cover.is_some() && n > 0,
                egui::Button::new(format!("Crear {n} subcuencas y su capa de polígonos")),
            )
            .clicked()
            && let Some(m) = cover
        {
            create_subcatchments(app, m);
        }
    }

    ui.separator();
    let total: f64 = flow.depressions.iter().map(|d| d.volume_m3).sum();
    ui.label(
        RichText::new(format!(
            "{} depresiones cerradas, {total:.1} m³",
            flow.depressions.len()
        ))
        .strong(),
    );
    ui.label(muted(
        "Pueden ser bajos reales o errores del DEM (puentes, alcantarillas, ruido).",
    ));
    egui::Grid::new("deps")
        .num_columns(5)
        .striped(true)
        .spacing([18.0, 4.0])
        .show(ui, |ui| {
            for t in [
                "Volumen [m³]",
                "Área [m²]",
                "Prof. máx. [m]",
                "Cota desborde [m]",
                "Punto más bajo (X, Y)",
            ] {
                ui.label(RichText::new(t).strong());
            }
            ui.end_row();
            for d in flow.depressions.iter().take(50) {
                ui.label(format!("{:.2}", d.volume_m3));
                ui.label(format!("{:.1}", d.area_m2));
                ui.label(format!("{:.3}", d.max_depth_m));
                ui.label(format!("{:.3}", d.spill_m));
                ui.label(format!("{:.2}, {:.2}", d.lowest[0], d.lowest[1]));
                ui.end_row();
            }
        });
    if flow.depressions.len() > 50 {
        ui.label(muted("Se listan las 50 de mayor volumen."));
    }
}

/// Crea una subcuenca por cuenca delimitada y una capa con sus polígonos.
fn create_subcatchments(app: &mut AppState, material: Uuid) {
    let h = &app.hydro;
    let (Some(a), Some(b)) = (&h.analysis, &h.basins) else {
        return;
    };
    let Some(crs) = &a.raster.crs else { return };
    let Some(o) = app.open.as_mut() else { return };
    let terrain = o
        .project
        .terrains
        .iter()
        .find(|t| t.id == a.terrain)
        .map_or("?", |t| t.name.as_str());
    let mut layer = VectorLayer::new(
        format!("Cuencas D8 ({terrain})"),
        crs.label(),
        crs.wkt.clone(),
    );
    let base = last_number("S", o.project.subcatchments.iter().map(|s| &s.name));
    let mut subs = Vec::new();
    for (k, (basin, parts)) in b.basins.basins.iter().zip(&b.polygons).enumerate() {
        let name = format!("S{}", base + k + 1);
        let z = |ring: &Vec<[f64; 2]>| ring.iter().map(|p| [p[0], p[1], 0.0]).collect();
        for p in parts {
            layer.push(
                FeatureClass::Unclassified,
                name.clone(),
                Geometry::Polygon {
                    exterior: z(&p.exterior),
                    holes: p.holes.iter().map(z).collect(),
                },
                false,
            );
        }
        subs.push(Subcatchment {
            id: Uuid::new_v4(),
            name,
            area_m2: basin.area_m2,
            cover: full_cover(material),
            origin: format!(
                "D8 sobre '{terrain}', aporte ≥ {:.4} ha, salida ({:.2}, {:.2})",
                b.min_area_m2 / 1e4,
                basin.outlet[0],
                basin.outlet[1]
            ),
        });
    }
    layer.import_report.push(format!(
        "{STATIC_LABEL}. Delimitación D8 con aporte mínimo {:.4} ha.",
        b.min_area_m2 / 1e4
    ));
    let n = subs.len();
    o.project.subcatchments.extend(subs);
    crate::vector_ui::add_layer(app, layer);
    app.hydro.section = Section::Subcatchments;
    app.push_log(Level::Info, format!("{n} subcuencas creadas"));
}

/// Superposición en la vista 2D, debajo de la geometría.
pub(crate) fn paint_overlay(
    app: &mut AppState,
    ctx: &egui::Context,
    painter: &egui::Painter,
    xf: &MapXform,
) {
    let active = app.terrain.active;
    let h = &mut app.hydro;
    let Some(a) = h.analysis.as_ref().filter(|a| active == Some(a.terrain)) else {
        return;
    };
    let mut shown = false;
    if h.show_depressions || h.show_streams || h.show_spread {
        if h.tex.as_ref().is_none_or(|t| t.1 != h.min_area_ha) {
            let img = overlay_image(
                a,
                [h.show_depressions, h.show_streams, h.show_spread],
                h.min_area_ha * 1e4,
            );
            h.tex = Some((
                ctx.load_texture("hydro_overlay", img, TextureOptions::NEAREST),
                h.min_area_ha,
            ));
        }
        if let Some((tex, _)) = &h.tex {
            let (x0, y0, x1, y1) = a.raster.bounds();
            painter.image(
                tex.id(),
                egui::Rect::from_two_pos(xf.to_screen([x0, y1]), xf.to_screen([x1, y0])),
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            shown = true;
        }
    }
    if h.show_basins
        && let Some(b) = &h.basins
    {
        let mut mesh = egui::Mesh::default();
        let stroke = Stroke::new(1.5, Color32::from_rgb(250, 235, 180));
        let rings = b
            .polygons
            .iter()
            .flatten()
            .flat_map(|p| std::iter::once(&p.exterior).chain(&p.holes));
        for ring in rings {
            let mut prev: Option<egui::Pos2> = None;
            for q in ring.iter().chain(ring.first()) {
                let q = xf.to_screen(*q);
                match prev {
                    Some(p) if p.distance(q) < 0.5 => continue,
                    Some(p) => push_segment(&mut mesh, p, q, stroke),
                    None => {}
                }
                prev = Some(q);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
        shown = true;
    }
    if shown {
        let at = xf.rect.left_top() + egui::vec2(10.0, 10.0);
        let g = painter.layout_no_wrap(
            STATIC_LABEL.into(),
            egui::FontId::proportional(12.0),
            Color32::from_gray(235),
        );
        painter.rect_filled(
            egui::Rect::from_min_size(at, g.size()).expand(4.0),
            2.0,
            Color32::from_black_alpha(170),
        );
        painter.galley(at, g, Color32::WHITE);
    }
}

fn overlay_image(
    a: &Analysis,
    [depressions, streams, spread]: [bool; 3],
    min_area_m2: f64,
) -> ColorImage {
    let (r, f) = (&a.raster, &a.flow);
    let step = r.width.max(r.height).div_ceil(MAX_TEX).max(1);
    let (w, h) = (r.width.div_ceil(step), r.height.div_ceil(step));
    let deepest = f
        .depressions
        .iter()
        .map(|d| d.max_depth_m)
        .fold(0.0, f64::max)
        .max(1e-6);
    let min_cells = min_area_m2 / f.cell_area;
    // Máximo por bloque: al submuestrear no se cortan los cauces.
    let mut depth = vec![0f32; w * h];
    let mut acc = vec![0u32; w * h];
    let mut area = vec![0f32; w * h];
    for (c, z) in r.data.iter().enumerate() {
        if z.is_nan() {
            continue;
        }
        let k = (c / r.width / step) * w + (c % r.width) / step;
        depth[k] = depth[k].max(f.filled[c] - z);
        acc[k] = acc[k].max(f.accumulation[c]);
        area[k] = area[k].max(f.spread[c]);
    }
    let most = area.iter().fold(2f32, |a, b| a.max(*b)).ln();
    let pixels = depth
        .iter()
        .zip(&acc)
        .zip(&area)
        .map(|((d, n), a)| {
            if streams && *n as f64 >= min_cells {
                Color32::from_rgb(40, 200, 235)
            } else if depressions && *d > 0.0 {
                let t = (*d as f64 / deepest).sqrt();
                Color32::from_rgba_unmultiplied(20, 50, 160, (70.0 + 170.0 * t) as u8)
            } else if spread && *a > 0.0 {
                let t = a.ln() / most;
                Color32::from_rgba_unmultiplied(40, 160, 215, (230.0 * t) as u8)
            } else {
                Color32::TRANSPARENT
            }
        })
        .collect();
    ColorImage::new([w, h], pixels)
}

// ---------------------------------------------------------- lluvia neta

fn excess(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(o) = app.open.as_ref() else { return };
    let h = &mut app.hydro;
    ui.colored_label(
        theme::WARN,
        "Balance vertical por subcuenca, sin tránsito: no es un hidrograma ni un caudal.",
    );
    let p = &o.project;
    if p.storms.is_empty() || p.subcatchments.is_empty() {
        ui.label(muted("Se necesitan al menos una tormenta y una subcuenca."));
        return;
    }
    h.storm = h.storm.min(p.storms.len() - 1);
    ui.horizontal(|ui| {
        ui.label("Tormenta");
        egui::ComboBox::from_id_salt("excess_storm")
            .selected_text(&p.storms[h.storm].name)
            .show_ui(ui, |ui| {
                for (i, s) in p.storms.iter().enumerate() {
                    ui.selectable_value(&mut h.storm, i, &s.name);
                }
            });
        ui.label("Paso");
        ui.add(
            egui::DragValue::new(&mut h.dt_s)
                .range(1.0..=3600.0)
                .suffix(" s"),
        );
        if ui.button("Calcular").clicked() {
            let storm = p.storms[h.storm].clone();
            let rows = p
                .subcatchments
                .iter()
                .map(|s| {
                    subcatchment_excess(s, &p.materials, &storm.hyetograph, h.dt_s)
                        .map_err(|e| e.to_string())
                })
                .collect();
            h.excess = Some(ExcessResult {
                storm,
                materials: p.materials.clone(),
                subcatchments: p.subcatchments.clone(),
                dt: h.dt_s,
                rows,
            });
        }
    });
    let Some(r) = &h.excess else { return };
    ui.label(format!("Tormenta '{}', paso {} s", r.storm.name, r.dt));
    if r.storm != p.storms[h.storm]
        || r.materials != p.materials
        || r.subcatchments != p.subcatchments
        || r.dt != h.dt_s
    {
        ui.colored_label(theme::WARN, "Desactualizado: cambiaron los datos.");
    }
    let mut total = ExcessBalance::default();
    let row = |ui: &mut egui::Ui, name: &str, area: f64, b: &ExcessBalance| {
        ui.label(name);
        ui.label(format!("{:.3}", area / 1e4));
        for v in [b.rain, b.infiltration, b.storage, b.excess] {
            ui.label(format!("{v:.2}"));
        }
        ui.label(format!("{:.3}", b.excess / b.rain.max(f64::MIN_POSITIVE)));
        ui.label(format!("{:.1e}", b.error()));
        ui.end_row();
    };
    egui::Grid::new("excess")
        .num_columns(8)
        .striped(true)
        .spacing([18.0, 4.0])
        .show(ui, |ui| {
            for t in [
                "Subcuenca",
                "Área [ha]",
                "Lluvia [m³]",
                "Infiltrado [m³]",
                "Retenido [m³]",
                "Escurre [m³]",
                "Coef.",
                "Error [m³]",
            ] {
                ui.label(RichText::new(t).strong());
            }
            ui.end_row();
            let mut area = 0.0;
            for (s, b) in r.subcatchments.iter().zip(&r.rows) {
                match b {
                    Ok(b) => {
                        row(ui, &s.name, s.area_m2, b);
                        area += s.area_m2;
                        total.rain += b.rain;
                        total.infiltration += b.infiltration;
                        total.storage += b.storage;
                        total.excess += b.excess;
                    }
                    Err(e) => {
                        ui.label(&s.name);
                        ui.colored_label(theme::ERROR, e);
                        ui.end_row();
                    }
                }
            }
            row(ui, "Total", area, &total);
        });
}
