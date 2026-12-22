//! Interfaz de superficie 2D: modelos, malla, corrida y resultados.
//!
//! No integra nada: la corrida va en `hydrosim-worker` y acá se leen sus
//! archivos.

use crate::app::{AppState, Level};
use crate::hydro_ui::{dirty, material_combo, muted, nice_step, unit_drag};
use crate::post_ui::Tab;
use crate::terrain_ui::{MapXform, active_raster};
use crate::theme;
use crate::vector_ui::{push_segment, selected_refs};
use crate::worker::{self, Worker, WorkerMessage};
use eframe::egui::{self, Color32, ColorImage, RichText, Stroke, TextureHandle, TextureOptions};
use hs_gis::Raster;
use hs_mesh::{Grid, MAX_CELLS, Side};
use hs_model::surface::{
    BoundaryCondition, BoundaryLine, Coarsening, CrestLines, Equations, FeatureRef, MaterialZone,
    RatingCurve, SurfaceModel, TimeSeries,
};
use hs_model::terrain::TerrainLayer;
use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
use hs_model::{Project, last_number};
use hs_post::map::Scale;
use hs_render::colormap::{WATER, sample};
use hs_simulation::results::new_run_dir;
use hs_simulation::{Field, Frames, Job, Prepared, Progress, Run, list_runs, prepare};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use uuid::Uuid;

/// Lado máximo de las texturas de la vista 2D.
const MAX_TEX: usize = 2048;
const MIN: f64 = 60.0;

/// Mapa elegido para mostrar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Depth,
    Speed,
    MaxDepth,
    MaxSpeed,
    MaxDepthSpeed,
    Arrival,
    /// Clase de peligrosidad.
    Hazard,
    /// Tirante máximo de la corrida elegida en Comparación menos el de ésta.
    Difference,
}

impl Kind {
    const ALL: [Self; 8] = [
        Self::Depth,
        Self::Speed,
        Self::MaxDepth,
        Self::MaxSpeed,
        Self::MaxDepthSpeed,
        Self::Arrival,
        Self::Hazard,
        Self::Difference,
    ];

    /// Nombre, unidad y factor desde SI.
    fn label(self) -> (&'static str, &'static str, f64) {
        match self {
            Self::Depth => ("Tirante", "m", 1.0),
            Self::Speed => ("Velocidad", "m/s", 1.0),
            Self::MaxDepth => ("Tirante máximo", "m", 1.0),
            Self::MaxSpeed => ("Velocidad máxima", "m/s", 1.0),
            Self::MaxDepthSpeed => ("Máximo de tirante × velocidad", "m²/s", 1.0),
            Self::Arrival => ("Llegada de 5 cm de agua", "min", 1.0 / MIN),
            Self::Hazard => ("Peligrosidad", "", 1.0),
            Self::Difference => ("Diferencia de tirante máximo", "m", 1.0),
        }
    }

    fn is_frame(self) -> bool {
        matches!(self, Self::Depth | Self::Speed)
    }
}

type MapKey = (PathBuf, Kind, usize);

struct Map {
    key: MapKey,
    value: Raster,
    /// Tirante con que se decide si la celda está mojada.
    depth: Option<Raster>,
    /// Tope de la escala.
    top: f64,
    /// Escala por clases en vez de continua.
    classes: Option<Scale>,
}

impl Map {
    fn wet(&self, k: usize, min_depth: f64) -> Option<f64> {
        let v = self.value.data[k];
        if self.classes.is_some() {
            // Ya trae sólo lo que se muestra.
            return (!v.is_nan()).then_some(v as f64);
        }
        let d = self.depth.as_ref().map_or(v, |d| d.data[k]);
        (!v.is_nan() && d as f64 >= min_depth).then_some(v as f64)
    }
}

struct Preview {
    /// Modelo con que se armó: si cambió, la vista previa ya no vale.
    model: SurfaceModel,
    data: Prepared,
    tex: Option<TextureHandle>,
}

struct ActiveRun {
    worker: Worker,
    dir: PathBuf,
    name: String,
    model: SurfaceModel,
    cells: usize,
    progress: Option<Progress>,
    started: std::time::Instant,
    cancelled: bool,
}

type PreviewJob = Receiver<Result<(SurfaceModel, Prepared), String>>;

pub(crate) struct SurfaceUi {
    model: usize,
    preview: Option<Preview>,
    preview_job: Option<PreviewJob>,
    show_mesh: bool,
    error: Option<String>,
    run: Option<ActiveRun>,
    /// Corridas en disco; `None` = hay que releer.
    runs: Option<Vec<Run>>,
    shown: usize,
    kind: Kind,
    show_map: bool,
    min_depth: f64,
    map: Option<Map>,
    map_job: Option<(MapKey, Receiver<Result<Map, String>>)>,
    /// Mapa que no se pudo leer: no reintentar en cada cuadro.
    map_failed: Option<MapKey>,
    /// Clave, tirante mínimo y tope con que se pintó.
    tex: Option<(MapKey, [f64; 2], TextureHandle)>,
    series: Option<(PathBuf, Vec<String>, Vec<Vec<f64>>)>,
    curve: usize,
}

impl Default for SurfaceUi {
    fn default() -> Self {
        Self {
            model: 0,
            preview: None,
            preview_job: None,
            show_mesh: true,
            error: None,
            run: None,
            runs: None,
            shown: 0,
            kind: Kind::MaxDepth,
            show_map: true,
            min_depth: 0.01,
            map: None,
            map_job: None,
            map_failed: None,
            tex: None,
            series: None,
            curve: 0,
        }
    }
}

impl Drop for SurfaceUi {
    fn drop(&mut self) {
        if let Some(r) = &self.run {
            r.worker.kill();
        }
    }
}

pub(crate) fn running(app: &AppState) -> bool {
    app.surface.run.is_some()
}

pub(crate) fn busy(app: &AppState) -> bool {
    let s = &app.surface;
    s.run.is_some() || s.preview_job.is_some() || s.map_job.is_some()
}

/// Instantes ya guardados de la corrida en marcha.
pub(crate) fn live_frames(app: &AppState) -> Option<Frames> {
    let r = app.surface.run.as_ref().filter(|r| !r.cancelled)?;
    let saved = r.progress.map_or(0, |p| p.saved);
    (saved > 0).then(|| Frames::live(&r.dir, &r.model, saved))
}

/// La otra corrida de la comparación cambió.
pub(crate) fn forget_difference(app: &mut AppState) {
    let s = &mut app.surface;
    if s.map.as_ref().is_some_and(|m| m.key.1 == Kind::Difference) {
        s.map = None;
        s.tex = None;
    }
    if s.map_job
        .as_ref()
        .is_some_and(|m| m.0.1 == Kind::Difference)
    {
        s.map_job = None;
    }
    s.map_failed = None;
}

/// Muestra en la vista 2D la diferencia con la otra corrida.
pub(crate) fn show_difference(app: &mut AppState) {
    app.surface.kind = Kind::Difference;
    app.surface.show_map = true;
}

pub(crate) fn runs(app: &AppState) -> &[Run] {
    app.surface.runs.as_deref().unwrap_or(&[])
}

/// Corrida elegida en Resultados.
pub(crate) fn chosen_run(app: &AppState) -> Option<&Run> {
    app.surface.runs.as_ref()?.get(app.surface.shown)
}

/// Al reproducir, el mapa 2D pasa a uno que cambie con el tiempo.
pub(crate) fn show_frames(app: &mut AppState) {
    let s = &mut app.surface;
    if !s.kind.is_frame() {
        s.kind = Kind::Depth;
    }
}

/// Tirante desde el que se dibuja agua (m).
pub(crate) fn min_depth(app: &AppState) -> f64 {
    app.surface.min_depth
}

/// Corrida elegida en Resultados, si se muestra en la vista 2D.
pub(crate) fn shown_run(app: &AppState) -> Option<&Run> {
    let s = &app.surface;
    s.runs.as_ref()?.get(s.shown).filter(|_| s.show_map)
}

pub(crate) fn status(app: &AppState) -> Option<String> {
    let r = app.surface.run.as_ref()?;
    Some(match &r.progress {
        Some(p) => format!("2D {:.0} %", 100.0 * p.time_s / p.duration_s),
        None => "2D: preparando".into(),
    })
}

pub(crate) fn poll(app: &mut AppState, ctx: &egui::Context) {
    if app.open.is_none() {
        return;
    }
    if let Some(rx) = &app.surface.preview_job {
        match rx.try_recv() {
            Ok(r) => {
                app.surface.preview_job = None;
                match r {
                    Ok((model, data)) => {
                        app.surface.preview = Some(Preview {
                            model,
                            data,
                            tex: None,
                        });
                        app.surface.show_mesh = true;
                    }
                    Err(e) => app.surface.error = Some(e),
                }
            }
            Err(TryRecvError::Disconnected) => {
                app.surface.preview_job = None;
                app.surface.error = Some("el armado de la malla se interrumpió".into());
            }
            Err(TryRecvError::Empty) => {}
        }
    }
    poll_run(app);
    poll_map(app, ctx);
}

fn poll_run(app: &mut AppState) {
    let Some(r) = app.surface.run.as_mut() else {
        return;
    };
    let msgs: Vec<_> = r.worker.rx.try_iter().collect();
    for m in msgs {
        let Some(r) = app.surface.run.as_mut() else {
            return;
        };
        match m {
            WorkerMessage::SurfaceStarted {
                active_cells,
                warnings,
            } => {
                r.cells = active_cells;
                for w in warnings {
                    app.push_log(Level::Warn, format!("Modelo 2D: {w}"));
                }
            }
            WorkerMessage::SurfaceProgress(p) => r.progress = Some(p),
            WorkerMessage::SurfaceFinished { dir } => {
                let name = r.name.clone();
                app.surface.run = None;
                match Run::open(&dir) {
                    Ok(run) => {
                        let s = &run.summary;
                        let e = s
                            .network
                            .as_ref()
                            .map_or(s.balance.relative_error, |n| n.balance.relative_error);
                        app.push_log(
                            Level::Info,
                            format!(
                                "'{name}' terminó en {:.1} s; error de volumen {e:.1e}",
                                run.summary.wall_s
                            ),
                        );
                        app.surface.runs = None;
                        app.surface.shown = 0;
                        app.surface.kind = Kind::MaxDepth;
                        app.surface.show_map = true;
                        app.surface.show_mesh = false;
                    }
                    Err(e) => app.push_log(Level::Error, format!("Resultados ilegibles: {e}")),
                }
            }
            WorkerMessage::Failed { error } => {
                let (dir, cancelled) = (r.dir.clone(), r.cancelled);
                app.surface.run = None;
                if cancelled {
                    // Resultados parciales de esta corrida: no sirven.
                    let _ = std::fs::remove_dir_all(&dir);
                    app.push_log(Level::Info, "Simulación 2D cancelada.");
                } else {
                    app.surface.error = Some(error.clone());
                    app.push_log(Level::Error, format!("La simulación 2D falló: {error}"));
                }
            }
            _ => {}
        }
    }
}

fn poll_map(app: &mut AppState, ctx: &egui::Context) {
    let root = app.open.as_ref().map(|o| o.store.root().to_path_buf());
    let s = &mut app.surface;
    if s.runs.is_none()
        && let Some(root) = root
    {
        s.runs = Some(list_runs(&root));
    }
    let mut failed = None;
    if let Some((key, rx)) = &s.map_job {
        match rx.try_recv() {
            Ok(Ok(m)) => {
                s.map = Some(m);
                s.map_job = None;
                ctx.request_repaint();
            }
            Ok(Err(e)) => failed = Some((key.clone(), e)),
            Err(TryRecvError::Disconnected) => {
                failed = Some((key.clone(), "lectura interrumpida".into()));
            }
            Err(TryRecvError::Empty) => {}
        }
    }
    if let Some((key, e)) = failed {
        s.map_job = None;
        s.map_failed = Some(key);
        app.push_log(Level::Error, format!("No se pudo leer el mapa: {e}"));
        return;
    }
    if s.kind.is_frame() {
        frame_map(app);
        return;
    }
    let Some(run) = s.runs.as_ref().and_then(|r| r.get(s.shown)) else {
        return;
    };
    if !s.show_map || s.map_job.is_some() {
        return;
    }
    // Diferencia y peligrosidad dependen también del tirante mínimo.
    let extra = match s.kind {
        Kind::Hazard | Kind::Difference => (1e4 * s.min_depth).round() as usize,
        _ => 0,
    };
    let other = match (s.kind, app.post.other()) {
        (Kind::Difference, None) => return,
        (Kind::Difference, o) => o.cloned(),
        _ => None,
    };
    let key = (run.dir.clone(), s.kind, extra);
    if s.map.as_ref().is_some_and(|m| m.key == key) || s.map_failed.as_ref() == Some(&key) {
        return;
    }
    let (run, k, min_depth) = (run.clone(), key.clone(), s.min_depth);
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(load_map(&run, other.as_deref(), k, min_depth).map_err(|e| e.to_string()));
    });
    s.map_job = Some((key, rx));
}

/// Mapa del instante que marca la línea de tiempo. Acá no se interpola.
fn frame_map(app: &mut AppState) {
    let s = &mut app.surface;
    let (Some(v), Some(dir)) = (app.playback.view(), app.playback.directory()) else {
        return;
    };
    let Some((_, scene)) = app.playback.scene().filter(|_| s.show_map) else {
        return;
    };
    let (k, snapshot) = v.a;
    let speed = s.kind == Kind::Speed;
    let top = v.tops[usize::from(speed)];
    let key = (dir.clone(), s.kind, k);
    if let Some(m) = s.map.as_mut().filter(|m| m.key == key) {
        m.top = top;
        return;
    }
    let bed = &scene.bed;
    if (snapshot.width, snapshot.height) != (bed.width, bed.height) {
        return;
    }
    let raster = |f: &dyn Fn(&[f32; 4]) -> f32| Raster {
        data: snapshot
            .cells
            .iter()
            .map(|c| if c[0] < 0.0 { f32::NAN } else { f(c) })
            .collect(),
        crs: bed.crs.clone(),
        ..*bed
    };
    s.map = Some(Map {
        key,
        value: raster(&|c| if speed { c[1].hypot(c[2]) } else { c[0] }),
        depth: speed.then(|| raster(&|c| c[0])),
        top,
        classes: None,
    });
}

fn load_map(
    run: &Run,
    other: Option<&Path>,
    key: MapKey,
    min_depth: f64,
) -> hs_core::HsResult<Map> {
    let classes = |value, scale| Map {
        value,
        depth: None,
        key: key.clone(),
        top: 0.0,
        classes: Some(scale),
    };
    let field = match key.1 {
        Kind::Hazard => {
            let (mut value, class) = hs_post::hazard_map(run, min_depth)?;
            for (v, c) in value.data.iter_mut().zip(class) {
                *v = c.map_or(f32::NAN, |c| c as u8 as f32);
            }
            return Ok(classes(value, Scale::hazard()));
        }
        Kind::Difference => {
            let other = other.ok_or_else(|| {
                hs_core::HsError::InvalidInput("falta elegir la otra corrida".into())
            })?;
            let c = hs_post::compare(run, &Run::open(other)?, min_depth)?;
            return Ok(classes(c.difference, Scale::difference()));
        }
        Kind::MaxDepth | Kind::Depth => Field::MaxDepth,
        Kind::MaxSpeed | Kind::Speed => Field::MaxSpeed,
        Kind::MaxDepthSpeed => Field::MaxDepthSpeed,
        Kind::Arrival => Field::Arrival,
    };
    let m = Map {
        value: run.load(field)?,
        depth: (field != Field::MaxDepth)
            .then(|| run.load(Field::MaxDepth))
            .transpose()?,
        key,
        top: 0.0,
        classes: None,
    };
    Ok(with_top(m, min_depth))
}

/// Tope = percentil 99 de lo mojado: un pozo aislado no aplasta la escala.
fn with_top(mut m: Map, min_depth: f64) -> Map {
    let mut v: Vec<f64> = (0..m.value.data.len())
        .filter_map(|k| m.wet(k, min_depth))
        .collect();
    let k = (v.len() as f64 * 0.99) as usize;
    m.top = if v.is_empty() {
        0.0
    } else {
        let k = k.min(v.len() - 1);
        *v.select_nth_unstable_by(k, f64::total_cmp).1
    };
    m
}

// ------------------------------------------------------------- panel

/// Celda más chica que se puede escribir (m).
const MIN_CELL: f64 = 0.001;

/// Ancho y alto que cubre la malla (m).
struct Extent {
    size: [f64; 2],
    /// `false` si el dominio está en otro CRS: vale el terreno entero, que es
    /// el máximo.
    exact: bool,
}

fn extent(p: &Project, m: &SurfaceModel, t: &TerrainLayer) -> Extent {
    let g = &t.geo_transform;
    let all = [t.width as f64 * g[1].abs(), t.height as f64 * g[5].abs()];
    let Some(d) = m.domain else {
        return Extent {
            size: all,
            exact: true,
        };
    };
    let bounds = p
        .vectors
        .iter()
        .find(|l| l.id == d.layer && t.crs_wkt.as_ref() == Some(&l.crs_wkt))
        .and_then(|l| l.feature(d.feature))
        .and_then(|f| f.geometry.bounds());
    match bounds {
        None => Extent {
            size: all,
            exact: false,
        },
        Some(b) => {
            let (x0, y1) = (g[0], g[3]);
            let w = b[2].min(x0 + all[0]) - b[0].max(x0);
            let h = b[3].min(y1) - b[1].max(y1 - all[1]);
            Extent {
                size: [w.max(0.0), h.max(0.0)],
                exact: true,
            }
        }
    }
}

/// Celda más chica, en centímetros enteros, con la que la malla no pasa de
/// [`MAX_CELLS`].
fn smallest_cell([w, h]: [f64; 2]) -> f64 {
    // Una fila y una columna de más: el recorte al dominio puede agregarlas.
    let cells = |cm: f64| (100.0 * w / cm + 2.0) * (100.0 * h / cm + 2.0);
    let mut cm = (100.0 * (w * h / MAX_CELLS as f64).sqrt()).ceil().max(1.0);
    while cells(cm) > MAX_CELLS as f64 {
        cm += 1.0;
    }
    cm / 100.0
}

fn feature_name(p: &Project, r: FeatureRef) -> String {
    let Some(l) = p.vectors.iter().find(|l| l.id == r.layer) else {
        return "(capa eliminada)".into();
    };
    match l.feature(r.feature) {
        Some(f) => format!("{} · {} {}", l.name, f.geometry.kind_label(), f.id),
        None => format!("{} · (elemento eliminado)", l.name),
    }
}

pub(crate) fn panel(app: &mut AppState, ui: &mut egui::Ui) {
    if app.open.is_none() {
        ui.label(muted("Sin proyecto abierto."));
        return;
    }
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .id_salt("surface_scroll")
        .show(ui, |ui| {
            models(app, ui);
            ui.separator();
            actions(app, ui);
        });
}

fn models(app: &mut AppState, ui: &mut egui::Ui) {
    let selected = selected_refs(app);
    let active_terrain = app.terrain.active;
    let Some(o) = app.open.as_mut() else { return };
    let p = &mut o.project;
    let sel = &mut app.surface.model;
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (i, m) in p.surface_models.iter().enumerate() {
            ui.selectable_value(sel, i, &m.name);
        }
        let ready = active_terrain.filter(|_| !p.materials.is_empty());
        let add = ui.add_enabled(ready.is_some(), egui::Button::new("+ Agregar modelo"));
        if add.clicked()
            && let Some(terrain) = ready
            && let Some(t) = p.terrains.iter().find(|t| t.id == terrain)
        {
            let last = last_number("Modelo ", p.surface_models.iter().map(|m| &m.name));
            p.surface_models.push(SurfaceModel {
                id: Uuid::new_v4(),
                name: format!("Modelo {}", last + 1),
                terrain,
                cell_size: (t.cell_size() * 100.0).round().max(1.0) / 100.0,
                domain: None,
                building_layers: p
                    .vectors
                    .iter()
                    .filter(|v| polygons(v, FeatureClass::Building) > 0)
                    .map(|v| v.id)
                    .collect(),
                default_material: p.materials[0].id,
                zones: Vec::new(),
                boundaries: Vec::new(),
                perimeter: Some(BoundaryCondition::FreeFall),
                storm: p.storms.first().map(|s| s.id),
                duration_s: 3600.0,
                output_every_s: 300.0,
                network: None,
                network_step_s: None,
                equations: Equations::Full,
                coarsening: None,
                crests: vec![],
            });
            *sel = p.surface_models.len() - 1;
            changed = true;
        }
    });
    if active_terrain.is_none() {
        ui.colored_label(theme::WARN, "Primero importá un terreno.");
    } else if p.materials.is_empty() {
        ui.colored_label(theme::WARN, "Primero agregá un material en Hidrología.");
    }
    *sel = (*sel).min(p.surface_models.len().saturating_sub(1));
    let i = *sel;
    let mut action = None;
    if let Some(mut m) = p.surface_models.get(i).cloned() {
        let before = m.clone();
        ui.separator();
        action = editor(ui, p, &mut m, &selected);
        if m != before {
            p.surface_models[i] = m;
            changed = true;
        }
    }
    match action {
        Some(Action::Remove) => {
            p.surface_models.remove(i);
            *sel = i.saturating_sub(1);
            changed = true;
        }
        Some(Action::Duplicate) => {
            let mut m = p.surface_models[i].clone();
            m.id = Uuid::new_v4();
            m.name += " (copia)";
            p.surface_models.insert(i + 1, m);
            *sel = i + 1;
            changed = true;
        }
        None => {}
    }
    if changed {
        app.surface.error = None;
        dirty(app);
    }
}

pub(crate) fn combo<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    v: &mut T,
    items: &[(T, String)],
) {
    let text = items
        .iter()
        .find(|i| i.0 == *v)
        .map_or("(inexistente)", |i| &i.1);
    egui::ComboBox::from_id_salt(salt)
        .selected_text(text)
        .show_ui(ui, |ui| {
            for (k, t) in items {
                ui.selectable_value(v, *k, t);
            }
        });
}

/// Dónde se pueden usar celdas más grandes que la elegida.
fn coarsening(ui: &mut egui::Ui, p: &Project, m: &mut SurfaceModel) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            let mut levels = m.coarsening.map_or(0, |c| c.levels);
            let before = levels;
            let mut items = vec![(0, "no".to_string())];
            items.extend((1..=Coarsening::MAX_LEVELS).map(|l| {
                let size = m.cell_size * f64::from(1u32 << l);
                (l, format!("hasta {} veces ({size} m)", 1 << l))
            }));
            combo(ui, ("coarsening", m.id), &mut levels, &items);
            if levels != before {
                m.coarsening = (levels > 0).then(|| Coarsening {
                    levels,
                    ..m.coarsening.unwrap_or_default()
                });
            }
            if let Some(c) = &mut m.coarsening {
                ui.label("donde el terreno no tiene desniveles bruscos de más de");
                ui.add(
                    crate::number::drag(&mut c.relief_m)
                        .range(0.0..=10.0)
                        .speed(0.01)
                        .suffix(" m"),
                );
            }
        });
        if m.coarsening.is_some() {
            let zones: usize = p
                .vectors
                .iter()
                .map(|v| polygons(v, FeatureClass::Detail))
                .sum();
            ui.label(muted(format!(
                "Aproximado: en la validación cambió el nivel máximo hasta 10 cm frente a todas \
                 las celdas chicas. Siguen chicos el contorno, los edificios, las bocas de la red, \
                 los cambios de material y los polígonos de clase {} ({zones}). Se calcula en la CPU.",
                FeatureClass::Detail.label()
            )));
        }
    });
}

/// Líneas de quiebre que levantan las celdas que cruzan.
fn crests(ui: &mut egui::Ui, p: &Project, m: &mut SurfaceModel) {
    ui.vertical(|ui| {
        let mut any = false;
        for v in &p.vectors {
            let lines = || {
                v.features.iter().filter(|f| {
                    f.class == FeatureClass::Breakline && !matches!(f.geometry, Geometry::Point(_))
                })
            };
            let n = lines().count();
            let at = m.crests.iter().position(|c| c.layer == v.id);
            if n == 0 && at.is_none() {
                continue;
            }
            any = true;
            let leveled = n > 0 && lines().all(|f| f.has_z);
            ui.horizontal(|ui| {
                let mut on = at.is_some();
                if ui.checkbox(&mut on, format!("{} ({n})", v.name)).changed() {
                    m.crests.retain(|c| c.layer != v.id);
                    if on {
                        m.crests.push(CrestLines {
                            layer: v.id,
                            height_m: (!leveled).then_some(0.15),
                        });
                    }
                }
                let Some(c) = m.crests.iter_mut().find(|c| c.layer == v.id) else {
                    return;
                };
                let mut own = c.height_m.is_none();
                let before = own;
                let items = [
                    (true, "cota de la línea"),
                    (false, "altura sobre el terreno"),
                ]
                .map(|(k, t)| (k, t.to_string()));
                combo(ui, ("crest", m.id, v.id), &mut own, &items);
                if own != before {
                    c.height_m = (!own).then_some(0.15);
                }
                if let Some(h) = &mut c.height_m {
                    ui.add(
                        crate::number::drag(h)
                            .range(0.01..=100.0)
                            .speed(0.01)
                            .suffix(" m"),
                    );
                }
                if own && !leveled {
                    ui.colored_label(theme::WARN, "hay líneas sin cota");
                }
            });
        }
        ui.label(muted(if any {
            "Ocupan una celda de ancho, sin huecos. El agua pasa por encima si supera su altura."
        } else {
            "No hay capas con líneas de clase Línea de quiebre."
        }));
    });
}

/// Qué hacer con el modelo entero.
enum Action {
    Remove,
    Duplicate,
}

fn editor(
    ui: &mut egui::Ui,
    p: &Project,
    m: &mut SurfaceModel,
    selected: &[(FeatureRef, bool)],
) -> Option<Action> {
    let mut action = None;
    let id = m.id;
    egui::Grid::new(("surface", id))
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Nombre");
            ui.horizontal(|ui| {
                ui.add_sized([220.0, 20.0], egui::TextEdit::singleline(&mut m.name));
                let r = ui.button("Duplicar").on_hover_text(
                    "Para probar una variante y comparar las dos corridas en Resultados.",
                );
                if r.clicked() {
                    action = Some(Action::Duplicate);
                }
                if ui.button("Eliminar modelo").clicked() {
                    action = Some(Action::Remove);
                }
            });
            ui.end_row();

            ui.label("Terreno");
            let items: Vec<_> = p.terrains.iter().map(|t| (t.id, t.name.clone())).collect();
            combo(ui, ("terrain", id), &mut m.terrain, &items);
            ui.end_row();

            ui.label("Tamaño de celda");
            ui.horizontal(|ui| {
                // Más lento cuanto más chica: que se pueda afinar arrastrando.
                let speed = (0.02 * m.cell_size).clamp(0.001, 1.0);
                ui.add(
                    crate::number::drag(&mut m.cell_size)
                        .range(MIN_CELL..=1000.0)
                        .speed(speed)
                        .max_decimals(3)
                        .suffix(" m"),
                );
                if let Some(t) = p.terrains.iter().find(|t| t.id == m.terrain) {
                    let e = extent(p, m, t);
                    let n = e.size[0] * e.size[1] / m.cell_size.powi(2);
                    let what = if m.domain.is_some() { "hasta " } else { "" };
                    ui.label(muted(format!(
                        "terreno {:.2} m · {what}{} celdas",
                        t.cell_size(),
                        thousands(n)
                    )));
                    let min = smallest_cell(e.size);
                    if e.exact && m.cell_size < min {
                        ui.colored_label(
                            theme::WARN,
                            format!(
                                "Mínimo para esta extensión: {min} m. Para bajar más, usá un dominio más chico."
                            ),
                        );
                    }
                }
            });
            ui.end_row();

            ui.label("Celdas más grandes");
            coarsening(ui, p, m);
            ui.end_row();

            ui.label("Dominio");
            ui.horizontal(|ui| {
                match m.domain {
                    None => ui.label("Todo el terreno"),
                    Some(d) => ui.label(feature_name(p, d)),
                };
                let polygon = match selected {
                    [(r, true)] => Some(*r),
                    _ => None,
                };
                if ui
                    .add_enabled(
                        polygon.is_some(),
                        egui::Button::new("Usar polígono seleccionado"),
                    )
                    .clicked()
                {
                    m.domain = polygon;
                }
                if m.domain.is_some() && ui.button("Todo el terreno").clicked() {
                    m.domain = None;
                }
            });
            ui.end_row();

            ui.label("Edificios que bloquean");
            ui.vertical(|ui| {
                let mut any = false;
                for v in &p.vectors {
                    let n = polygons(v, FeatureClass::Building);
                    if n == 0 && !m.building_layers.contains(&v.id) {
                        continue;
                    }
                    any = true;
                    let mut on = m.building_layers.contains(&v.id);
                    if ui.checkbox(&mut on, format!("{} ({n})", v.name)).changed() {
                        m.building_layers.retain(|k| *k != v.id);
                        if on {
                            m.building_layers.push(v.id);
                        }
                    }
                }
                if !any {
                    ui.label(muted("No hay capas con edificios."));
                }
            });
            ui.end_row();

            ui.label("Cordones y muros");
            crests(ui, p, m);
            ui.end_row();

            ui.label("Material base");
            material_combo(ui, ("base", id), &p.materials, &mut m.default_material);
            ui.end_row();

            ui.label("Zonas de material");
            zones(ui, p, m);
            ui.end_row();

            ui.label("Tormenta");
            let mut items = vec![(None, "(sin lluvia)".to_string())];
            items.extend(p.storms.iter().map(|s| (Some(s.id), s.name.clone())));
            combo(ui, ("storm", id), &mut m.storm, &items);
            ui.end_row();

            ui.label("Red de drenaje");
            let mut items = vec![(None, "(sin red)".to_string())];
            items.extend(p.networks.iter().map(|n| (Some(n.id), n.name.clone())));
            combo(ui, ("network", id), &mut m.network, &items);
            ui.end_row();

            if m.network.is_some() {
                ui.label("Paso de la red");
                ui.horizontal(|ui| {
                    let mut auto = m.network_step_s.is_none();
                    if ui.checkbox(&mut auto, "automático").changed() {
                        m.network_step_s = (!auto).then_some(0.5);
                    }
                    if let Some(dt) = &mut m.network_step_s {
                        ui.add(
                            crate::number::drag(dt)
                                .range(0.01..=60.0)
                                .speed(0.01)
                                .suffix(" s"),
                        );
                    }
                });
                ui.end_row();
            }

            ui.label("Ecuaciones");
            let items = [Equations::Full, Equations::LocalInertial].map(|e| (e, e.label().into()));
            combo(ui, ("equations", id), &mut m.equations, &items);
            ui.end_row();

            ui.label("Duración");
            unit_drag(ui, &mut m.duration_s, MIN, " min", 1e5, 1.0);
            ui.end_row();

            ui.label("Guardar cada");
            unit_drag(ui, &mut m.output_every_s, MIN, " min", 1e5, 0.1);
            ui.end_row();
        });

    ui.add_space(6.0);
    ui.label(RichText::new("Bordes").strong());
    let mut drop = None;
    for (k, b) in m.boundaries.iter_mut().enumerate() {
        ui.push_id((id, k), |ui| {
            ui.horizontal(|ui| {
                ui.add_sized([140.0, 20.0], egui::TextEdit::singleline(&mut b.name));
                ui.label(muted(feature_name(p, b.line)));
                if ui.button("Quitar").clicked() {
                    drop = Some(k);
                }
            });
            ui.indent("cond", |ui| condition(ui, &mut b.condition, true));
        });
    }
    if let Some(k) = drop {
        m.boundaries.remove(k);
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                !selected.is_empty(),
                egui::Button::new("+ Borde en lo seleccionado"),
            )
            .on_disabled_hover_text("Seleccioná en la Vista 2D una línea o un polígono")
            .clicked()
        {
            for (line, _) in selected {
                let last = last_number("Borde ", m.boundaries.iter().map(|b| &b.name));
                m.boundaries.push(BoundaryLine {
                    name: format!("Borde {}", last + 1),
                    line: *line,
                    condition: BoundaryCondition::FreeFall,
                });
            }
        }
        ui.label(muted(
            "Una línea toma el contorno a menos de una celda; un polígono, el que encierra.",
        ));
    });
    ui.push_id((id, "rest"), |ui| {
        ui.horizontal(|ui| {
            ui.label("Resto del contorno");
            let mut open = m.perimeter.is_some();
            ui.selectable_value(&mut open, false, "Pared");
            ui.selectable_value(&mut open, true, "Salida");
            if open != m.perimeter.is_some() {
                m.perimeter = open.then_some(BoundaryCondition::FreeFall);
            }
        });
        if let Some(c) = &mut m.perimeter {
            ui.indent("cond", |ui| condition(ui, c, false));
        }
    });
    action
}

fn polygons(l: &VectorLayer, class: FeatureClass) -> usize {
    l.features
        .iter()
        .filter(|f| f.class == class && matches!(f.geometry, Geometry::Polygon { .. }))
        .count()
}

fn zones(ui: &mut egui::Ui, p: &Project, m: &mut SurfaceModel) {
    // Capa y clase, sólo combinaciones que tienen polígonos.
    let mut sources = Vec::new();
    for v in &p.vectors {
        for class in FeatureClass::ALL {
            let n = polygons(v, class);
            if n > 0 && class != FeatureClass::Building {
                sources.push((
                    (v.id, class),
                    format!("{} · {} ({n})", v.name, class.label()),
                ));
            }
        }
    }
    ui.vertical(|ui| {
        let mut drop = None;
        for (k, z) in m.zones.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let mut s = (z.layer, z.class);
                combo(ui, ("zone", k), &mut s, &sources);
                (z.layer, z.class) = s;
                material_combo(ui, ("zone_mat", k), &p.materials, &mut z.material);
                if ui.button("Quitar").clicked() {
                    drop = Some(k);
                }
            });
        }
        if let Some(k) = drop {
            m.zones.remove(k);
        }
        if let Some(((layer, class), _)) = sources.first() {
            if ui.button("+ Zona").clicked() {
                m.zones.push(MaterialZone {
                    layer: *layer,
                    class: *class,
                    material: m.default_material,
                });
            }
        } else {
            ui.label(muted("No hay polígonos para usar como zonas."));
        }
    });
}

fn condition(ui: &mut egui::Ui, c: &mut BoundaryCondition, inflow: bool) {
    let mut options = vec![
        BoundaryCondition::FreeFall,
        BoundaryCondition::NormalDepth { slope: 0.005 },
    ];
    if inflow {
        options.push(BoundaryCondition::Discharge(TimeSeries::constant(0.0)));
        options.push(BoundaryCondition::Stage(TimeSeries::constant(0.0)));
        options.push(BoundaryCondition::Rating(RatingCurve {
            points: vec![(0.0, 0.0), (1.0, 1.0)],
        }));
    }
    ui.horizontal(|ui| {
        let same = |a: &BoundaryCondition, b: &BoundaryCondition| {
            std::mem::discriminant(a) == std::mem::discriminant(b)
        };
        for o in options {
            if ui.selectable_label(same(c, &o), o.label()).clicked() && !same(c, &o) {
                *c = o;
            }
        }
    });
    match c {
        BoundaryCondition::FreeFall => {}
        BoundaryCondition::NormalDepth { slope } => {
            ui.horizontal(|ui| {
                ui.label("Pendiente");
                unit_drag(ui, slope, 0.01, " %", 100.0, 0.01);
            });
        }
        BoundaryCondition::Discharge(s) => series_editor(ui, s, "Caudal [m³/s]", 0.0),
        BoundaryCondition::Stage(s) => series_editor(ui, s, "Cota [m]", f64::NEG_INFINITY),
        BoundaryCondition::Rating(c) => rating_editor(ui, c),
    }
}

/// Tabla cota–caudal; mantiene las dos columnas crecientes.
fn rating_editor(ui: &mut egui::Ui, c: &mut RatingCurve) {
    let mut drop = None;
    let n = c.points.len();
    egui::Grid::new("rating").num_columns(3).show(ui, |ui| {
        ui.label(muted("Cota del agua [m]"));
        ui.label(muted("Caudal [m³/s]"));
        ui.end_row();
        for k in 0..n {
            let before = k.checked_sub(1).map(|j| c.points[j]);
            let after = c.points.get(k + 1).copied();
            let (z, q) = &mut c.points[k];
            let lo = before.map_or(f64::NEG_INFINITY, |p| p.0 + 0.001);
            let hi = after.map_or(f64::INFINITY, |p| (p.0 - 0.001).max(lo));
            ui.add(
                crate::number::drag(z)
                    .range(lo..=hi)
                    .speed(0.01)
                    .max_decimals(3),
            );
            if k == 0 {
                // Empieza en la cota desde la que sale agua.
                ui.label("0");
            } else {
                let lo = before.map_or(0.0, |p| p.1);
                let hi = after.map_or(f64::INFINITY, |p| p.1.max(lo));
                ui.add(
                    crate::number::drag(q)
                        .range(lo..=hi)
                        .speed(0.01)
                        .max_decimals(4),
                );
            }
            if n > 2 && k > 0 && ui.button("Quitar").clicked() {
                drop = Some(k);
            }
            ui.end_row();
        }
    });
    if let Some(k) = drop {
        c.points.remove(k);
    }
    if ui.button("+ Punto").clicked() {
        let (z, q) = c.points[c.points.len() - 1];
        c.points.push((z + 0.5, q));
    }
}

/// Tabla tiempo–valor; mantiene los tiempos crecientes.
pub(crate) fn series_editor(ui: &mut egui::Ui, s: &mut TimeSeries, label: &str, min: f64) {
    let mut drop = None;
    egui::Grid::new("series").num_columns(3).show(ui, |ui| {
        ui.label(muted("Tiempo [min]"));
        ui.label(muted(label));
        ui.end_row();
        for k in 0..s.points.len() {
            let lo = if k == 0 {
                0.0
            } else {
                s.points[k - 1].0 / MIN + 0.01
            };
            let hi = s
                .points
                .get(k + 1)
                .map_or(1e6, |q| (q.0 / MIN - 0.01).max(lo));
            let mut t = s.points[k].0 / MIN;
            if ui
                .add(
                    // Una serie importada puede venir más seguida que lo que
                    // deja escribir la tabla: no se toca.
                    crate::number::drag(&mut t)
                        .range(lo..=hi)
                        .clamp_existing_to_range(false)
                        .speed(0.5),
                )
                .changed()
            {
                s.points[k].0 = t * MIN;
            }
            ui.add(
                crate::number::drag(&mut s.points[k].1)
                    .range(min..=f64::INFINITY)
                    .speed(0.01)
                    .max_decimals(4),
            );
            if s.points.len() > 1 && ui.button("Quitar").clicked() {
                drop = Some(k);
            }
            ui.end_row();
        }
    });
    if let Some(k) = drop {
        s.points.remove(k);
    }
    if ui.button("+ Punto").clicked() {
        let (t, v) = s.points.last().copied().unwrap_or((0.0, 0.0));
        s.points.push((t + 10.0 * MIN, v));
    }
}

pub(crate) fn thousands(n: f64) -> String {
    let s = format!("{n:.0}");
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

fn job(app: &AppState) -> Option<Result<Job, String>> {
    let o = app.open.as_ref()?;
    let m = o.project.surface_models.get(app.surface.model)?;
    Some(Job::new(o.store.root().to_path_buf(), &o.project, m.id).map_err(|e| e.to_string()))
}

fn start_preview(app: &mut AppState) {
    let Some(j) = job(app) else { return };
    app.surface.error = None;
    let j = match j {
        Ok(j) => j,
        Err(e) => {
            app.surface.error = Some(e);
            return;
        }
    };
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let r = j
            .surface_model()
            .cloned()
            .and_then(|m| Ok((m, prepare(&j)?)));
        let _ = tx.send(r.map_err(|e| e.to_string()));
    });
    app.surface.preview_job = Some(rx);
}

fn start_run(app: &mut AppState) {
    let Some(j) = job(app) else { return };
    app.surface.error = None;
    let r = j.and_then(|mut j| {
        j.processor = app.gpu.processor();
        let m = j.surface_model().map_err(|e| e.to_string())?;
        let (dir, name, model) = (new_run_dir(&j.root, m), m.name.clone(), m.clone());
        let worker = worker::spawn_surface(&j, &dir)
            .map_err(|e| format!("no se pudo iniciar el proceso de cálculo: {e}"))?;
        Ok(ActiveRun {
            worker,
            dir,
            name,
            model,
            cells: 0,
            progress: None,
            started: std::time::Instant::now(),
            cancelled: false,
        })
    });
    match r {
        Ok(r) => {
            app.push_log(Level::Info, format!("Simulación 2D lanzada: {}", r.name));
            app.surface.run = Some(r);
        }
        Err(e) => app.surface.error = Some(e),
    }
}

fn actions(app: &mut AppState, ui: &mut egui::Ui) {
    let current = app
        .open
        .as_ref()
        .and_then(|o| o.project.surface_models.get(app.surface.model))
        .cloned();
    let Some(current) = current else { return };
    let (mut preview, mut run) = (false, false);
    ui.horizontal(|ui| {
        let s = &mut app.surface;
        preview = ui
            .add_enabled(s.preview_job.is_none(), egui::Button::new("Armar malla"))
            .clicked();
        run = ui
            .add_enabled(s.run.is_none(), egui::Button::new("Simular"))
            .clicked();
        if s.preview_job.is_some() {
            ui.spinner();
            ui.label("Armando malla…");
        }
    });
    if preview {
        start_preview(app);
    }
    if run {
        start_run(app);
    }
    crate::gpu_ui::section(app, ui);
    let s = &mut app.surface;
    if let Some(e) = &s.error {
        ui.colored_label(theme::ERROR, e);
    }
    if let Some(r) = &mut s.run {
        let p = r.progress;
        let f = p.map_or(0.0, |p| p.time_s / p.duration_s);
        ui.add(egui::ProgressBar::new(f as f32).show_percentage());
        if let Some(p) = p {
            let left = r.started.elapsed().as_secs_f64() * (1.0 - f) / f.max(1e-6);
            ui.label(format!(
                "{}: t = {:.1} de {:.1} min · dt {:.3} s · {} celdas · faltan ~{}",
                r.name,
                p.time_s / MIN,
                p.duration_s / MIN,
                p.dt_s,
                thousands(r.cells as f64),
                if left < 90.0 {
                    format!("{left:.0} s")
                } else {
                    format!("{:.0} min", left / MIN)
                }
            ));
            ui.label(muted(format!(
                "Agua en el modelo {:.1} m³ · error de volumen {:.1e}",
                p.storage_m3, p.relative_error
            )));
        } else {
            ui.label("Preparando…");
        }
        if ui
            .add_enabled(!r.cancelled, egui::Button::new("Cancelar simulación"))
            .clicked()
        {
            r.cancelled = true;
            r.worker.kill();
        }
    }
    if let Some(v) = &s.preview {
        if v.model != current {
            ui.label(muted(
                "La malla mostrada es de otra versión del modelo; volvé a armarla.",
            ));
        }
        ui.checkbox(&mut s.show_mesh, "Mostrar malla en la Vista 2D");
        let r = &v.data.report;
        ui.label(format!(
            "{} celdas activas · {} ocupadas por edificios",
            thousands(r.active as f64),
            thousands(r.blocked as f64)
        ));
        if r.raised > 0 {
            ui.label(format!(
                "{} levantadas por cordones y muros",
                thousands(r.raised as f64)
            ));
        }
        if v.data.grid.blocks.is_some() {
            ui.label(muted(format!(
                "Con todas del tamaño más chico serían {}.",
                thousands(r.uniform as f64)
            )));
        }
        for (n, f) in v.data.boundary_names.iter().zip(&r.faces) {
            ui.label(format!(
                "{n}: {f} caras ({:.1} m)",
                *f as f64 * v.data.grid.dx
            ));
        }
        if let Some(n) = &v.data.network {
            ui.label(format!(
                "Red: {} bocas y {} descargas al terreno · paso {:.2} s",
                n.layout.connections.len(),
                n.layout.outfalls.len(),
                n.step_s
            ));
        }
        for w in &v.data.warnings {
            ui.colored_label(theme::WARN, w);
        }
    }
}

// ------------------------------------------------------------ resultados

/// Modelo y fecha.
pub(crate) fn run_label(r: &Run) -> String {
    let t = r.summary.finished_utc.with_timezone(&chrono::Local);
    format!("{} — {}", r.summary.model, t.format("%d/%m/%Y %H:%M"))
}

pub(crate) fn results(app: &mut AppState, ui: &mut egui::Ui) {
    if app.open.is_none() {
        ui.label(muted("Sin proyecto abierto."));
        return;
    }
    let s = &mut app.surface;
    let runs = s.runs.as_deref().unwrap_or(&[]);
    if runs.is_empty() {
        ui.label(muted("Sin corridas. Superficie 2D > Simular."));
        return;
    }
    s.shown = s.shown.min(runs.len() - 1);
    ui.horizontal_wrapped(|ui| {
        let items: Vec<_> = runs
            .iter()
            .enumerate()
            .map(|(i, r)| (i, run_label(r)))
            .collect();
        combo(ui, "runs", &mut s.shown, &items);
        let kinds: Vec<_> = Kind::ALL
            .iter()
            .map(|k| (*k, k.label().0.to_string()))
            .collect();
        combo(ui, "kind", &mut s.kind, &kinds);
        ui.checkbox(&mut s.show_map, "Mostrar en la Vista 2D");
        ui.label("desde");
        unit_drag(ui, &mut s.min_depth, 0.01, " cm de agua", 1000.0, 0.1);
        // Con cero, lo seco también contaría como agua.
        s.min_depth = s.min_depth.max(1e-4);
    });
    if s.kind.is_frame() {
        ui.horizontal_wrapped(|ui| crate::playback::controls(app, ui));
    }
    let s = &mut app.surface;
    let Some(run) = s.runs.as_ref().and_then(|r| r.get(s.shown)) else {
        return;
    };
    let sm = &run.summary;
    ui.horizontal_wrapped(|ui| {
        let tab = &mut app.post.tab;
        ui.selectable_value(tab, Tab::Surface, "Superficie");
        if let Some(n) = &sm.network {
            ui.selectable_value(tab, Tab::Network, format!("Red: {}", n.name));
        } else if *tab == Tab::Network {
            *tab = Tab::Surface;
        }
        ui.selectable_value(tab, Tab::Sections, "Secciones");
        ui.selectable_value(tab, Tab::Compare, "Comparación");
        ui.selectable_value(tab, Tab::Export, "Informe y exportación");
    });
    match (app.post.tab, &sm.network) {
        (Tab::Network, Some(n)) => {
            ui.separator();
            let height = ui.available_height();
            egui::ScrollArea::both()
                .auto_shrink([false, false])
                .id_salt("net_results_scroll")
                .show(ui, |ui| {
                    crate::network_ui::results(&mut app.network, ui, run, n, height)
                });
            return;
        }
        (Tab::Sections | Tab::Compare | Tab::Export, _) => {
            ui.separator();
            crate::post_ui::panel(app, ui);
            return;
        }
        _ => {}
    }
    if s.series.as_ref().is_none_or(|x| x.0 != run.dir) {
        let (h, c) = run.series().unwrap_or_default();
        s.series = Some((run.dir.clone(), h, c));
    }
    ui.separator();
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .id_salt("results_scroll")
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| summary_table(ui, run));
                ui.add_space(16.0);
                let Some((_, head, cols)) = &s.series else {
                    return;
                };
                // Columnas de caudal por borde: a partir de la octava.
                if head.len() <= 7 {
                    return;
                }
                ui.vertical(|ui| {
                    let items: Vec<_> = sm
                        .boundaries
                        .iter()
                        .enumerate()
                        .map(|(k, n)| (k, format!("Caudal neto saliente: {n}")))
                        .collect();
                    s.curve = s.curve.min(items.len() - 1);
                    combo(ui, "curve", &mut s.curve, &items);
                    if let Some(q) = cols.get(7 + s.curve) {
                        line_plot(ui, "Caudal [m³/s]", "m³/s", &cols[0], q, true);
                    }
                });
            });
        });
}

fn summary_table(ui: &mut egui::Ui, run: &Run) {
    let (s, b) = (&run.summary, &run.summary.balance);
    egui::Grid::new("run_summary")
        .num_columns(4)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            let m3 = |v: f64| format!("{v:.2} m³");
            for (a, b) in [
                (
                    ("Lluvia", m3(b.rain)),
                    ("Tirante máximo", format!("{:.3} m", s.max_depth)),
                ),
                (
                    ("Entrada", m3(b.inflow)),
                    ("Velocidad máxima", format!("{:.2} m/s", s.max_speed)),
                ),
                (
                    ("Infiltración", m3(b.infiltration)),
                    ("Froude máximo", format!("{:.2}", s.max_froude)),
                ),
                (
                    ("Salida", m3(b.outflow)),
                    ("Celda", format!("{} m", s.cell_size)),
                ),
                (
                    ("Queda en superficie", m3(b.storage)),
                    ("Celdas activas", thousands(s.active_cells as f64)),
                ),
                (
                    ("Desde la red", m3(b.from_network)),
                    ("Hacia la red", m3(b.to_network)),
                ),
                (
                    ("Error de volumen", format!("{:.1e}", b.relative_error)),
                    ("Pasos", format!("{} (dt mín. {:.3} s)", s.steps, s.dt_min)),
                ),
            ] {
                ui.label(muted(a.0));
                ui.label(a.1);
                ui.label(muted(b.0));
                ui.label(b.1);
                ui.end_row();
            }
        });
    for w in &s.warnings {
        ui.colored_label(theme::WARN, w);
    }
    ui.label(muted(run.dir.display().to_string()));
}

/// Curva en función del tiempo, con lectura bajo el cursor.
/// `zero`: la escala incluye el cero y la curva arranca de él.
pub(crate) fn line_plot(
    ui: &mut egui::Ui,
    label: &str,
    unit: &str,
    t: &[f64],
    v: &[f64],
    zero: bool,
) {
    let size = egui::vec2(ui.available_width().clamp(280.0, 620.0), 170.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(rect);
    let plot = egui::Rect::from_min_max(
        rect.min + egui::vec2(52.0, 20.0),
        rect.max - egui::vec2(12.0, 32.0),
    );
    let t_end = t.last().copied().unwrap_or(0.0) / MIN;
    let start = if zero {
        0.0
    } else {
        v.first().copied().unwrap_or(0.0)
    };
    let hi = v.iter().copied().fold(start, f64::max);
    let lo = v.iter().copied().fold(start, f64::min);
    let ink = ui.visuals().text_color();
    let font = egui::FontId::proportional(11.0);
    let text = |at, align, s: String, c| {
        p.text(at, align, s, font.clone(), c);
    };
    text(
        rect.min + egui::vec2(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        label.into(),
        ink,
    );
    if t_end <= 0.0 || hi - lo <= 0.0 {
        text(
            plot.center(),
            egui::Align2::CENTER_CENTER,
            if zero { "Sin caudal" } else { "Sin cambios" }.into(),
            theme::MUTED,
        );
        return;
    }
    let step = nice_step(hi - lo, 4.0);
    let (k0, k1) = ((lo / step).floor() as i64, (hi / step).ceil() as i64);
    let (bottom, top) = (k0 as f64 * step, k1 as f64 * step);
    let x = |t: f64| plot.left() + (t / t_end) as f32 * plot.width();
    let y = |v: f64| plot.bottom() - ((v - bottom) / (top - bottom)) as f32 * plot.height();
    for k in k0..=k1 {
        let v = k as f64 * step;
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
    for k in 0..=(t_end / st * (1.0 + 1e-9)) as usize {
        let v = k as f64 * st;
        text(
            egui::pos2(x(v), plot.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            format!("{}", (v * 1e6).round() / 1e6),
            theme::MUTED,
        );
    }
    text(
        egui::pos2(plot.center().x, rect.bottom()),
        egui::Align2::CENTER_BOTTOM,
        "Tiempo [min]".into(),
        ink,
    );
    let pts: Vec<_> = zero
        .then(|| egui::pos2(x(0.0), y(0.0)))
        .into_iter()
        .chain(t.iter().zip(v).map(|(t, v)| egui::pos2(x(t / MIN), y(*v))))
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(2.0, theme::ACCENT)));
    if let Some(q) = resp.hover_pos().filter(|q| plot.x_range().contains(q.x)) {
        let near = (0..t.len()).min_by(|a, b| {
            (x(t[*a] / MIN) - q.x)
                .abs()
                .total_cmp(&(x(t[*b] / MIN) - q.x).abs())
        });
        if let Some(k) = near {
            let at = egui::pos2(x(t[k] / MIN), y(v[k]));
            p.vline(
                at.x,
                plot.y_range(),
                Stroke::new(1.0, Color32::from_gray(120)),
            );
            p.circle_filled(at, 4.0, theme::ACCENT);
            resp.on_hover_text_at_pointer(format!("{:.1} min\n{:.4} {unit}", t[k] / MIN, v[k]));
        }
    }
}

// ------------------------------------------------------------- vista 2D

/// Mapa cargado que corresponde mostrar.
fn visible_map(app: &AppState) -> Option<&Map> {
    let s = &app.surface;
    let m = s.map.as_ref()?;
    let dir = if s.kind.is_frame() {
        app.playback.directory()?
    } else {
        &chosen_run(app)?.dir
    };
    // Mientras carga otro instante se sigue viendo el anterior.
    (s.show_map && m.key.0 == *dir && m.key.1 == s.kind).then_some(m)
}

/// Valor del mapa en la celda bajo el cursor.
pub(crate) fn value_at(app: &AppState, p: [f64; 2]) -> Option<String> {
    let s = &app.surface;
    let m = visible_map(app)?;
    let r = &m.value;
    let (c, l) = r.geo.world_to_pixel(p[0], p[1]);
    if c < 0.0 || l < 0.0 || c >= r.width as f64 || l >= r.height as f64 {
        return None;
    }
    let (name, unit, f) = m.key.1.label();
    let v = m.wet(l as usize * r.width + c as usize, s.min_depth)?;
    if m.key.1 == Kind::Hazard {
        let scale = m.classes.as_ref()?;
        return Some(scale.labels[scale.class(v) as usize].clone());
    }
    Some(format!("{name} {:.3} {unit}", v * f))
}

fn image(painter: &egui::Painter, xf: &MapXform, tex: &TextureHandle, [x0, y0, x1, y1]: [f64; 4]) {
    painter.image(
        tex.id(),
        egui::Rect::from_two_pos(xf.to_screen([x0, y1]), xf.to_screen([x1, y0])),
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

pub(crate) fn paint_overlay(
    app: &mut AppState,
    ctx: &egui::Context,
    painter: &egui::Painter,
    xf: &MapXform,
) {
    if active_raster(app).is_none() {
        return;
    }
    let visible = visible_map(app).is_some();
    let s = &mut app.surface;
    if let Some(m) = s.map.as_ref().filter(|_| visible) {
        let stale = s
            .tex
            .as_ref()
            .is_none_or(|t| t.0 != m.key || t.1 != [s.min_depth, m.top]);
        let fresh = stale.then(|| {
            let img = map_image(m, s.min_depth);
            let tex = ctx.load_texture("surface_map", img, TextureOptions::NEAREST);
            (m.key.clone(), [s.min_depth, m.top], tex)
        });
        let (x0, y0, x1, y1) = m.value.bounds();
        if fresh.is_some() {
            s.tex = fresh;
        }
        if let Some((_, _, tex)) = &s.tex {
            image(painter, xf, tex, [x0, y0, x1, y1]);
        }
    }
    if s.show_mesh
        && let Some(v) = &mut s.preview
    {
        paint_mesh(ctx, painter, xf, v);
    }
}

fn map_image(m: &Map, min_depth: f64) -> ColorImage {
    let r = &m.value;
    let step = r.width.max(r.height).div_ceil(MAX_TEX).max(1);
    let (w, h) = (r.width.div_ceil(step), r.height.div_ceil(step));
    let mut px = vec![Color32::TRANSPARENT; w * h];
    let mut best = vec![f64::NEG_INFINITY; w * h];
    for k in 0..r.data.len() {
        // Al reducir queda el mayor: un hilo de agua no desaparece.
        let Some(v) = m.wet(k, min_depth) else {
            continue;
        };
        let q = (k / r.width / step) * w + (k % r.width) / step;
        if v > best[q] {
            best[q] = v;
            let c = match &m.classes {
                Some(s) => s.colors[s.class(v) as usize],
                None => sample(&WATER, (v / m.top.max(1e-12)) as f32).map(|c| (c * 255.0) as u8),
            };
            px[q] = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 225);
        }
    }
    ColorImage::new([w, h], px)
}

pub(crate) fn map_visible(app: &AppState) -> bool {
    visible_map(app).is_some()
}

/// Escala del mapa mostrado, por encima de la geometría.
pub(crate) fn paint_legend(app: &AppState, painter: &egui::Painter, view: egui::Rect) {
    let Some(m) = visible_map(app) else { return };
    let (kind, top) = (m.key.1, m.top);
    if let Some(s) = &m.classes {
        class_legend(painter, view, kind.label().0, s);
        return;
    }
    let time = app.playback.frame_time(m.key.2).filter(|_| kind.is_frame());
    let (name, unit, f) = kind.label();
    let title = match time {
        Some(t) => format!("{name} [{unit}] · {:.1} min", t / MIN),
        None => format!("{name} [{unit}]"),
    };
    scale(painter, view, title, top * f);
}

/// Una muestra de color por clase.
fn class_legend(painter: &egui::Painter, view: egui::Rect, title: &str, s: &Scale) {
    let font = egui::FontId::proportional(12.0);
    let ink = Color32::from_gray(235);
    let rows: Vec<_> = s
        .labels
        .iter()
        .map(|l| painter.layout_no_wrap(l.clone(), font.clone(), ink))
        .collect();
    let w = rows.iter().map(|g| g.size().x + 26.0).fold(180.0, f32::max);
    let h = 18.0 * (rows.len() + 1) as f32;
    let at = view.left_bottom() + egui::vec2(14.0, -h - 44.0);
    let frame = egui::Rect::from_min_size(at, egui::vec2(w, h)).expand(6.0);
    painter.rect_filled(frame, 2.0, Color32::from_black_alpha(190));
    painter.text(at, egui::Align2::LEFT_TOP, title, font, ink);
    for (k, (g, c)) in rows.into_iter().zip(&s.colors).enumerate() {
        let y = at.y + 18.0 * (k + 1) as f32;
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(at.x, y + 2.0), egui::vec2(18.0, 11.0)),
            0.0,
            Color32::from_rgb(c[0], c[1], c[2]),
        );
        painter.galley(egui::pos2(at.x + 26.0, y), g, ink);
    }
}

/// Escala de color del agua, de cero a `top`.
pub(crate) fn scale(painter: &egui::Painter, view: egui::Rect, title: String, top: f64) {
    let font = egui::FontId::proportional(12.0);
    let ink = Color32::from_gray(235);
    let g = painter.layout_no_wrap(title, font.clone(), ink);
    let w = g.size().x.max(200.0);
    let at = view.left_bottom() + egui::vec2(14.0, -100.0);
    let frame = egui::Rect::from_min_size(at, egui::vec2(w, 50.0)).expand(6.0);
    painter.rect_filled(frame, 2.0, Color32::from_black_alpha(190));
    painter.galley(at, g, ink);
    let bar = egui::Rect::from_min_size(at + egui::vec2(0.0, 19.0), egui::vec2(200.0, 10.0));
    for i in 0..50 {
        let c = sample(&WATER, i as f32 / 49.0).map(|c| (c * 255.0) as u8);
        let x = bar.left() + i as f32 * 4.0;
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(x, bar.top()), egui::vec2(4.0, 10.0)),
            0.0,
            Color32::from_rgb(c[0], c[1], c[2]),
        );
    }
    let digits = if top < 10.0 { 2 } else { 0 };
    for (t, align, s) in [
        (0.0, egui::Align2::LEFT_TOP, "0".to_string()),
        (
            0.5,
            egui::Align2::CENTER_TOP,
            format!("{:.digits$}", 0.5 * top),
        ),
        (1.0, egui::Align2::RIGHT_TOP, format!("≥ {:.digits$}", top)),
    ] {
        let x = bar.left() + t * bar.width();
        painter.text(
            egui::pos2(x, bar.bottom() + 3.0),
            align,
            s,
            font.clone(),
            ink,
        );
    }
}

/// Cuadrícula de una malla con bloques: las celdas si se distinguen; si no, el
/// contorno de los bloques.
fn paint_blocks(painter: &egui::Painter, xf: &MapXform, g: &Grid, line: Stroke) {
    const APART: f64 = 7.0;
    let view = xf.world_rect();
    for first in (0..g.len()).step_by(hs_mesh::BLOCK) {
        let size = g.size(first);
        let [x, y] = g.center(first);
        let (x0, y1) = (x - 0.5 * size, y + 0.5 * size);
        let side = size * hs_mesh::SIDE as f64;
        let hidden = x0 > view[2] || x0 + side < view[0] || y1 < view[1] || y1 - side > view[3];
        if hidden || side / xf.scale < APART {
            continue;
        }
        let parts = if size / xf.scale >= APART {
            hs_mesh::SIDE
        } else {
            1
        };
        for k in 0..=parts {
            let d = side * k as f64 / parts as f64;
            let (a, b) = ([x0 + d, y1], [x0 + d, y1 - side]);
            painter.line_segment([xf.to_screen(a), xf.to_screen(b)], line);
            let (a, b) = ([x0, y1 - d], [x0 + side, y1 - d]);
            painter.line_segment([xf.to_screen(a), xf.to_screen(b)], line);
        }
    }
}

/// Celdas activas teñidas, bordes en color y, de cerca, la cuadrícula.
fn paint_mesh(ctx: &egui::Context, painter: &egui::Painter, xf: &MapXform, v: &mut Preview) {
    let g = &v.data.grid;
    let tex = v.tex.get_or_insert_with(|| {
        let step = g.nx.max(g.ny).div_ceil(MAX_TEX).max(1);
        let (w, h) = (g.nx.div_ceil(step), g.ny.div_ceil(step));
        let px = (0..w * h)
            .map(|k| {
                let c = g.cell_at((k % w * step) as i64, (k / w * step) as i64);
                if c.is_some_and(|c| g.active[c]) {
                    Color32::TRANSPARENT
                } else {
                    Color32::from_black_alpha(150)
                }
            })
            .collect();
        ctx.load_texture(
            "surface_mesh",
            ColorImage::new([w, h], px),
            TextureOptions::NEAREST,
        )
    });
    let [x0, y1] = g.origin;
    let (x1, y0) = (x0 + g.nx as f64 * g.dx, y1 - g.ny as f64 * g.dx);
    image(painter, xf, tex, [x0, y0, x1, y1]);
    let line = Stroke::new(1.0, Color32::from_black_alpha(90));
    if g.blocks.is_some() {
        paint_blocks(painter, xf, g, line);
    } else if g.dx / xf.scale >= 7.0 {
        let b = xf.world_rect();
        let range = |a: f64, b: f64, n: usize| {
            let k = |v: f64| (v / g.dx).clamp(0.0, n as f64);
            k(a).floor() as usize..=k(b).ceil() as usize
        };
        for i in range(b[0] - x0, b[2] - x0, g.nx) {
            let x = x0 + i as f64 * g.dx;
            painter.line_segment([xf.to_screen([x, y0]), xf.to_screen([x, y1])], line);
        }
        for j in range(y1 - b[3], y1 - b[1], g.ny) {
            let y = y1 - j as f64 * g.dx;
            painter.line_segment([xf.to_screen([x0, y]), xf.to_screen([x1, y])], line);
        }
    }
    let mut mesh = egui::Mesh::default();
    for f in &g.faces {
        let [x, y] = g.center(f.cell as usize);
        let h = g.dx / 2.0;
        let (a, b) = match f.side {
            Side::West => ([x - h, y - h], [x - h, y + h]),
            Side::East => ([x + h, y - h], [x + h, y + h]),
            Side::North => ([x - h, y + h], [x + h, y + h]),
            Side::South => ([x - h, y - h], [x + h, y - h]),
        };
        let inflow = matches!(
            v.data.boundaries[f.boundary as usize],
            BoundaryCondition::Discharge(_) | BoundaryCondition::Stage(_)
        );
        let color = if inflow { theme::ACCENT } else { theme::WARN };
        push_segment(
            &mut mesh,
            xf.to_screen(a),
            xf.to_screen(b),
            Stroke::new(3.0, color),
        );
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smallest_cell_fits_the_limit() {
        for size in [[1000.0, 1000.0], [5230.0, 310.0], [12_000.0, 9_000.0]] {
            let c = smallest_cell(size);
            let n = |c: f64| (size[0] / c).ceil() * (size[1] / c).ceil();
            assert!(n(c) <= MAX_CELLS as f64, "{size:?}: {c}");
            assert!(n(c - 0.02) > MAX_CELLS as f64, "{size:?}: {c}");
        }
        assert_eq!(smallest_cell([10.0, 10.0]), 0.01);
    }
}
