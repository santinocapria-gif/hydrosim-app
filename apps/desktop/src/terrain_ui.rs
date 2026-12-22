//! Interfaz de terreno: importación (DEM, puntos), CRS, reproyección,
//! capas y vistas 2D/3D. El trabajo pesado corre en hilos de fondo.

use crate::app::{AppState, Level};
use crate::theme;
use eframe::egui::{self, Color32, ColorImage, RichText, TextureHandle, TextureOptions, Vec2};
use eframe::egui_wgpu;
use hs_gis::{ARGENTINA_CRS, Crs, Raster};
use hs_model::terrain::TerrainLayer;
use hs_render::terrain_renderer::TerrainStyle;
use hs_render::{OrbitCamera, TerrainMesh, TerrainRenderer};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use uuid::Uuid;

/// Lado máximo (en píxeles) de la textura de la vista 2D.
const MAX_TEX_2D: usize = 2048;
/// Lado máximo (en vértices) de la malla de visualización 3D.
const MAX_SIDE_3D: usize = 1024;

enum Job {
    Probed {
        path: PathBuf,
        crs: Option<Crs>,
    },
    Added {
        layer: Box<TerrainLayer>,
        raster: Arc<Raster>,
    },
    Loaded {
        id: Uuid,
        raster: Arc<Raster>,
    },
    Failed(String),
}

/// Selector de CRS: lista argentina + entrada libre (EPSG:xxxx, WKT, PROJ).
#[derive(Default)]
pub(crate) struct CrsPicker {
    text: String,
    checked: String,
    result: Option<Result<Crs, String>>,
}

impl CrsPicker {
    pub(crate) fn with(text: &str) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    /// Dibuja el selector y devuelve el CRS válido, si lo hay.
    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) -> Option<Crs> {
        ui.horizontal(|ui| {
            ui.label("CRS");
            ui.add(
                egui::TextEdit::singleline(&mut self.text)
                    .hint_text("EPSG:5347, WKT o PROJ")
                    .desired_width(220.0),
            );
            egui::ComboBox::from_id_salt("crs_ar")
                .selected_text("Argentina…")
                .show_ui(ui, |ui| {
                    for (code, name) in ARGENTINA_CRS {
                        if ui
                            .selectable_label(false, format!("{code}  {name}"))
                            .clicked()
                        {
                            self.text = format!("EPSG:{code}");
                        }
                    }
                });
        });
        if self.text != self.checked {
            self.checked = self.text.clone();
            self.result = if self.text.trim().is_empty() {
                None
            } else {
                Some(Crs::from_user_input(&self.text).map_err(|e| e.to_string()))
            };
        }
        match &self.result {
            Some(Ok(c)) => {
                let note = if c.is_metric_projected() {
                    ""
                } else {
                    "  (no proyectado en metros)"
                };
                ui.label(
                    RichText::new(format!("{}{note}", c.label())).color(if note.is_empty() {
                        theme::OK
                    } else {
                        theme::WARN
                    }),
                );
                Some(c.clone())
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(theme::ERROR));
                None
            }
            None => None,
        }
    }
}

enum Modal {
    ImportDem {
        path: PathBuf,
        crs: CrsPicker,
    },
    ImportPoints {
        path: PathBuf,
        crs: CrsPicker,
        cell: f64,
        max_edge: f64,
        use_max_edge: bool,
    },
    Reproject {
        id: Uuid,
        crs: CrsPicker,
        cell: f64,
    },
}

struct View2d {
    key: Option<Uuid>,
    tex: Option<TextureHandle>,
    /// Centro de la vista en coordenadas del CRS.
    center: (f64, f64),
    /// Metros por píxel de pantalla.
    scale: f64,
    fit_pending: bool,
}

impl Default for View2d {
    fn default() -> Self {
        Self {
            key: None,
            tex: None,
            center: (0.0, 0.0),
            scale: 1.0,
            fit_pending: true,
        }
    }
}

struct View3d {
    key: Option<Uuid>,
    mesh: Option<TerrainMesh>,
    renderer: Option<TerrainRenderer>,
    tex_id: Option<egui::TextureId>,
    camera: OrbitCamera,
    style: TerrainStyle,
    hover: Option<(f64, f64, f64)>,
}

impl Default for View3d {
    fn default() -> Self {
        Self {
            key: None,
            mesh: None,
            renderer: None,
            tex_id: None,
            camera: OrbitCamera::framing(100.0),
            style: TerrainStyle::default(),
            hover: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct TerrainUi {
    cache: HashMap<Uuid, Arc<Raster>>,
    loading: Option<Uuid>,
    pub(crate) active: Option<Uuid>,
    modal: Option<Modal>,
    jobs: Vec<Receiver<Job>>,
    busy: Vec<String>,
    view2d: View2d,
    view3d: View3d,
}

fn spawn(app: &mut AppState, what: &str, f: impl FnOnce() -> Job + Send + 'static) {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    app.terrain.jobs.push(rx);
    app.terrain.busy.push(what.to_string());
}

/// Elementos del menú "Terreno".
pub(crate) fn menu(app: &mut AppState, ui: &mut egui::Ui) {
    let has = app.open.is_some();
    if ui
        .add_enabled(has, egui::Button::new("Importar DEM (GeoTIFF, ASC, XYZ)…"))
        .clicked()
        && let Some(path) = rfd::FileDialog::new()
            .set_title("Importar modelo digital de elevación")
            .add_filter("Raster", &["tif", "tiff", "asc", "xyz", "vrt", "img"])
            .add_filter("Todos", &["*"])
            .pick_file()
    {
        let p = path.clone();
        spawn(
            app,
            "Leyendo metadatos del DEM",
            move || match hs_gis::probe_raster(&p) {
                Ok((_, _, crs)) => Job::Probed { path: p, crs },
                Err(e) => Job::Failed(format!("No se pudo leer {}: {e}", p.display())),
            },
        );
    }
    if ui
        .add_enabled(
            has,
            egui::Button::new("Importar puntos topográficos (TIN)…"),
        )
        .clicked()
        && let Some(path) = rfd::FileDialog::new()
            .set_title("Puntos X Y Z (CSV/TXT)")
            .add_filter("Texto", &["csv", "txt", "xyz", "pnt"])
            .pick_file()
    {
        let crs = CrsPicker::with(&project_crs_text(app));
        app.terrain.modal = Some(Modal::ImportPoints {
            path,
            crs,
            cell: 1.0,
            max_edge: 30.0,
            use_max_edge: true,
        });
    }
    let active = app.terrain.active;
    if ui
        .add_enabled(
            active.is_some(),
            egui::Button::new("Reproyectar capa activa…"),
        )
        .clicked()
        && let Some(id) = active
    {
        let cell = layer(app, id).map(|l| l.cell_size()).unwrap_or(1.0);
        app.terrain.modal = Some(Modal::Reproject {
            id,
            crs: CrsPicker::default(),
            cell,
        });
    }
}

fn project_crs_text(app: &AppState) -> String {
    app.open
        .as_ref()
        .and_then(|o| o.project.info.crs.clone())
        .unwrap_or_default()
}

fn layer(app: &AppState, id: Uuid) -> Option<&TerrainLayer> {
    app.open
        .as_ref()?
        .project
        .terrains
        .iter()
        .find(|t| t.id == id)
}

fn root(app: &AppState) -> Option<PathBuf> {
    app.open.as_ref().map(|o| o.store.root().to_path_buf())
}

/// Procesa trabajos terminados y carga la capa activa si hace falta.
pub(crate) fn poll(app: &mut AppState) {
    let mut done = Vec::new();
    let mut i = 0;
    while i < app.terrain.jobs.len() {
        match app.terrain.jobs[i].try_recv() {
            Ok(j) => {
                done.push(j);
                app.terrain.jobs.remove(i);
                if i < app.terrain.busy.len() {
                    app.terrain.busy.remove(i);
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                app.terrain.jobs.remove(i);
                if i < app.terrain.busy.len() {
                    app.terrain.busy.remove(i);
                }
            }
            Err(_) => i += 1,
        }
    }
    for j in done {
        match j {
            Job::Probed { path, crs: Some(_) } => start_import_dem(app, path, None),
            Job::Probed { path, crs: None } => {
                app.push_log(
                    Level::Warn,
                    format!("{} no declara CRS: elegilo para importar.", path.display()),
                );
                let crs = CrsPicker::with(&project_crs_text(app));
                app.terrain.modal = Some(Modal::ImportDem { path, crs });
            }
            Job::Added { layer, raster } => add_layer(app, *layer, raster),
            Job::Loaded { id, raster } => {
                app.terrain.cache.insert(id, raster);
                if app.terrain.loading == Some(id) {
                    app.terrain.loading = None;
                }
            }
            Job::Failed(e) => {
                app.terrain.loading = None;
                app.push_log(Level::Error, e);
            }
        }
    }
    // carga perezosa de la capa activa
    if let Some(id) = app.terrain.active
        && !app.terrain.cache.contains_key(&id)
        && app.terrain.loading.is_none()
        && let (Some(r), Some(l)) = (root(app), layer(app, id).cloned())
    {
        app.terrain.loading = Some(id);
        spawn(
            app,
            "Cargando terreno",
            move || match hs_terrain::load_raster(&r, &l) {
                Ok(raster) => Job::Loaded {
                    id,
                    raster: Arc::new(raster),
                },
                Err(e) => Job::Failed(format!("No se pudo cargar '{}': {e}", l.name)),
            },
        );
    }
}

fn start_import_dem(app: &mut AppState, path: PathBuf, crs: Option<Crs>) {
    let Some(r) = root(app) else { return };
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or("Terreno".into());
    spawn(
        app,
        "Importando DEM",
        move || match hs_terrain::import_raster(&r, &path, &name, crs) {
            Ok((layer, raster)) => Job::Added {
                layer: Box::new(layer),
                raster: Arc::new(raster),
            },
            Err(e) => Job::Failed(format!("Importación fallida: {e}")),
        },
    );
}

fn add_layer(app: &mut AppState, layer: TerrainLayer, raster: Arc<Raster>) {
    let id = layer.id;
    let name = layer.name.clone();
    let warnings = layer.warnings.clone();
    let label = layer.crs_label.clone();
    let epsg_def = raster
        .crs
        .as_ref()
        .map(|c| c.epsg.map(|e| format!("EPSG:{e}")).unwrap_or(c.wkt.clone()));
    let mut crs_note = None;
    if let Some(o) = app.open.as_mut() {
        match (&o.project.info.crs, &epsg_def) {
            (None, Some(def)) => {
                o.project.info.crs = Some(def.clone());
                crs_note = Some((
                    Level::Info,
                    format!("CRS del proyecto establecido: {label}"),
                ));
            }
            (Some(p), Some(def)) if p != def => {
                crs_note = Some((
                    Level::Warn,
                    format!(
                        "'{name}' está en {label}, distinto del CRS del proyecto ({p}). Reproyectalo antes de calcular."
                    ),
                ));
            }
            _ => {}
        }
        o.project.terrains.push(layer);
        o.dirty = true;
    }
    app.terrain.cache.insert(id, raster);
    app.terrain.active = Some(id);
    app.terrain.view2d.fit_pending = true;
    app.push_log(Level::Info, format!("Terreno agregado: {name}"));
    for w in warnings {
        app.push_log(Level::Warn, format!("{name}: {w}"));
    }
    if let Some((lv, t)) = crs_note {
        app.push_log(lv, t);
    }
}

/// Acción diferida que un modal aplica sobre el estado al cerrarse.
type ModalAction = Box<dyn FnOnce(&mut AppState)>;

/// Diálogos modales de terreno.
pub(crate) fn modals(app: &mut AppState, ctx: &egui::Context) {
    let Some(mut modal) = app.terrain.modal.take() else {
        return;
    };
    let mut keep = true;
    let mut action: Option<ModalAction> = None;
    match &mut modal {
        Modal::ImportDem { path, crs } => {
            egui::Window::new("Asignar CRS al DEM").collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label(format!("{} no declara sistema de coordenadas.", path.display()));
                ui.label(RichText::new("Elegí el CRS en que están sus coordenadas. No se reproyecta: sólo se declara.").color(theme::MUTED));
                let c = crs.ui(ui);
                ui.horizontal(|ui| {
                    if ui.add_enabled(c.is_some(), egui::Button::new("Importar")).clicked() {
                        let p = path.clone();
                        action = Some(Box::new(move |app: &mut AppState| start_import_dem(app, p, c)));
                        keep = false;
                    }
                    if ui.button("Cancelar").clicked() {
                        keep = false;
                    }
                });
            });
        }
        Modal::ImportPoints {
            path,
            crs,
            cell,
            max_edge,
            use_max_edge,
        } => {
            egui::Window::new("Puntos topográficos → TIN")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(path.display().to_string());
                    let c = crs.ui(ui);
                    ui.horizontal(|ui| {
                        ui.label("Celda del raster [m]");
                        ui.add(egui::DragValue::new(cell).range(0.05..=100.0).speed(0.05));
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(use_max_edge, "No interpolar triángulos con arista mayor a");
                        ui.add_enabled(
                            *use_max_edge,
                            egui::DragValue::new(max_edge)
                                .range(0.1..=10_000.0)
                                .suffix(" m"),
                        );
                    });
                    ui.label(
                        RichText::new("Interpolación lineal sobre triángulos de Delaunay.")
                            .color(theme::MUTED),
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(c.is_some(), egui::Button::new("Crear terreno"))
                            .clicked()
                        {
                            let (p, cs, me) =
                                (path.clone(), *cell, use_max_edge.then_some(*max_edge));
                            let c = c.clone().expect("validado");
                            action = Some(Box::new(move |app: &mut AppState| {
                                let Some(r) = root(app) else { return };
                                let name = p
                                    .file_stem()
                                    .map(|s| s.to_string_lossy().to_string())
                                    .unwrap_or("Puntos".into());
                                spawn(app, "Triangulando puntos", move || {
                                    match hs_terrain::derive_from_points(&r, &p, &name, c, cs, me) {
                                        Ok((l, ra)) => Job::Added {
                                            layer: Box::new(l),
                                            raster: Arc::new(ra),
                                        },
                                        Err(e) => Job::Failed(format!("TIN fallido: {e}")),
                                    }
                                });
                            }));
                            keep = false;
                        }
                        if ui.button("Cancelar").clicked() {
                            keep = false;
                        }
                    });
                });
        }
        Modal::Reproject { id, crs, cell } => {
            let id = *id;
            egui::Window::new("Reproyectar terreno")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("Crea una capa nueva; la original no se modifica.")
                            .color(theme::MUTED),
                    );
                    let c = crs.ui(ui);
                    ui.horizontal(|ui| {
                        ui.label("Celda de salida");
                        ui.add(
                            egui::DragValue::new(cell)
                                .range(0.05..=1000.0)
                                .speed(0.05)
                                .suffix(" (unid. CRS)"),
                        );
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(c.is_some(), egui::Button::new("Reproyectar"))
                            .clicked()
                        {
                            let cs = *cell;
                            let c = c.clone().expect("validado");
                            action = Some(Box::new(move |app: &mut AppState| {
                                let (Some(r), Some(parent)) = (root(app), layer(app, id).cloned())
                                else {
                                    return;
                                };
                                spawn(app, "Reproyectando", move || {
                                    match hs_terrain::derive_reprojected(&r, &parent, &c, cs) {
                                        Ok((l, ra)) => Job::Added {
                                            layer: Box::new(l),
                                            raster: Arc::new(ra),
                                        },
                                        Err(e) => Job::Failed(format!("Reproyección fallida: {e}")),
                                    }
                                });
                            }));
                            keep = false;
                        }
                        if ui.button("Cancelar").clicked() {
                            keep = false;
                        }
                    });
                });
        }
    }
    if keep {
        app.terrain.modal = Some(modal);
    }
    if let Some(a) = action {
        a(app);
    }
}

/// Indicador de trabajos en curso para la barra de estado.
pub(crate) fn busy_label(app: &AppState) -> Option<String> {
    app.terrain.busy.first().cloned()
}

/// Panel de capas: terrenos y capa activa.
pub(crate) fn layers_panel(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(o) = app.open.as_ref() else {
        ui.label(RichText::new("Sin proyecto.").color(theme::MUTED));
        return;
    };
    ui.label(RichText::new("Terreno").strong());
    if o.project.terrains.is_empty() {
        ui.label(RichText::new("Sin capas. Terreno > Importar DEM.").color(theme::MUTED));
    }
    let mut new_active = None;
    for t in &o.project.terrains {
        let selected = app.terrain.active == Some(t.id);
        let mark = if t.is_original() { "" } else { "  ↳ " };
        let r = ui.selectable_label(selected, format!("{mark}{}", t.name));
        if r.clicked() {
            new_active = Some(t.id);
        }
        r.on_hover_text(format!(
            "{}\n{}×{} celdas de {:.3}\n{}",
            t.crs_label,
            t.width,
            t.height,
            t.cell_size(),
            t.raster_file
        ));
    }
    if let Some(id) = new_active {
        app.terrain.active = Some(id);
        app.terrain.view2d.fit_pending = true;
    }
    ui.separator();
    crate::vector_ui::layers_panel(app, ui);
    ui.separator();
    crate::network_ui::layers_panel(app, ui);
}

/// Propiedades de la capa de terreno activa.
pub(crate) fn properties(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(id) = app.terrain.active else { return };
    let Some(t) = layer(app, id).cloned() else {
        return;
    };
    ui.separator();
    ui.label(RichText::new(format!("Terreno: {}", t.name)).strong());
    egui::Grid::new("terrain_props")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| {
                ui.label(k);
                ui.label(v);
                ui.end_row();
            };
            row(
                ui,
                "CRS",
                format!(
                    "{}{}",
                    t.crs_label,
                    if t.crs_assigned_by_user {
                        " (asignado)"
                    } else {
                        ""
                    }
                ),
            );
            row(ui, "Tamaño", format!("{} × {} celdas", t.width, t.height));
            row(ui, "Celda", format!("{:.3}", t.cell_size()));
            row(ui, "Cotas", format!("{:.2} a {:.2}", t.z_min, t.z_max));
            row(ui, "Sin dato", format!("{} celdas", t.nodata_cells));
            row(ui, "Origen", t.source_path.clone());
            row(
                ui,
                "Tipo",
                if t.is_original() {
                    "Original (copia inmutable)".into()
                } else {
                    "Derivada".into()
                },
            );
        });
    if !t.operations.is_empty() {
        ui.label(RichText::new("Operaciones").strong());
        for op in &t.operations {
            ui.label(format!("• {}", op.describe()));
        }
    }
    if !t.warnings.is_empty() {
        ui.label(RichText::new("Advertencias").strong());
        for w in &t.warnings {
            ui.label(RichText::new(format!("• {w}")).color(theme::WARN));
        }
    }
}

pub(crate) fn active_raster(app: &AppState) -> Option<(Uuid, Arc<Raster>)> {
    let id = app.terrain.active?;
    Some((id, app.terrain.cache.get(&id)?.clone()))
}

fn placeholder(app: &AppState, ui: &mut egui::Ui) -> bool {
    if app.open.is_none() {
        ui.label(RichText::new("Sin proyecto abierto.").color(theme::MUTED));
        return true;
    }
    if app.terrain.active.is_none() {
        ui.label(
            RichText::new("Sin terreno. Terreno > Importar DEM o puntos.").color(theme::MUTED),
        );
        return true;
    }
    if active_raster(app).is_none() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Cargando terreno…");
        });
        return true;
    }
    false
}

fn build_texture_2d(ctx: &egui::Context, r: &Raster) -> TextureHandle {
    let step = r.width.max(r.height).div_ceil(MAX_TEX_2D).max(1);
    let (w, h) = (r.width.div_ceil(step), r.height.div_ceil(step));
    let s = r.stats();
    let range = (s.max - s.min).max(1e-6);
    let cell = r.cell_size() * step as f64;
    let at = |c: isize, rr: isize| -> f32 {
        let c = (c.clamp(0, w as isize - 1) as usize * step).min(r.width - 1);
        let rr = (rr.clamp(0, h as isize - 1) as usize * step).min(r.height - 1);
        r.data[rr * r.width + c]
    };
    let mut pixels = Vec::with_capacity(w * h);
    for j in 0..h as isize {
        for i in 0..w as isize {
            let z = at(i, j);
            if z.is_nan() {
                pixels.push(Color32::TRANSPARENT);
                continue;
            }
            let k = [
                [at(i - 1, j - 1), at(i, j - 1), at(i + 1, j - 1)],
                [at(i - 1, j), z, at(i + 1, j)],
                [at(i - 1, j + 1), at(i, j + 1), at(i + 1, j + 1)],
            ];
            let shade = hs_render::colormap::hillshade(k, cell, 1.0);
            let base = hs_render::colormap::sample(
                &hs_render::colormap::HYPSOMETRIC,
                ((z as f64 - s.min) / range) as f32,
            );
            let f = 0.45 + 0.55 * shade;
            pixels.push(Color32::from_rgb(
                (base[0] * f * 255.0) as u8,
                (base[1] * f * 255.0) as u8,
                (base[2] * f * 255.0) as u8,
            ));
        }
    }
    let img = ColorImage::new([w, h], pixels);
    ctx.load_texture("terrain2d", img, TextureOptions::LINEAR)
}

/// Transformación mundo ↔ pantalla de la vista 2D.
#[derive(Clone, Copy)]
pub(crate) struct MapXform {
    pub(crate) rect: egui::Rect,
    pub(crate) center: (f64, f64),
    /// Unidades del CRS por píxel.
    pub(crate) scale: f64,
}

impl MapXform {
    pub(crate) fn to_screen(self, p: [f64; 2]) -> egui::Pos2 {
        egui::pos2(
            self.rect.center().x + ((p[0] - self.center.0) / self.scale) as f32,
            self.rect.center().y - ((p[1] - self.center.1) / self.scale) as f32,
        )
    }
    pub(crate) fn to_world(self, p: egui::Pos2) -> [f64; 2] {
        [
            self.center.0 + (p.x - self.rect.center().x) as f64 * self.scale,
            self.center.1 - (p.y - self.rect.center().y) as f64 * self.scale,
        ]
    }
    /// `[xmin, ymin, xmax, ymax]` visibles.
    pub(crate) fn world_rect(self) -> [f64; 4] {
        let a = self.to_world(self.rect.left_bottom());
        let b = self.to_world(self.rect.right_top());
        [a[0], a[1], b[0], b[1]]
    }
}

impl AppState {
    /// Pide reencuadrar la vista 2D en el próximo cuadro.
    pub(crate) fn terrain_fit(&mut self) {
        self.terrain.view2d.fit_pending = true;
    }
}

/// Vista 2D: relieve sombreado y geometría vectorial; desplazamiento/zoom,
/// coordenadas y cota bajo el cursor, dibujo y edición.
pub(crate) fn view2d(app: &mut AppState, ui: &mut egui::Ui) {
    if app.open.is_none() {
        ui.label(RichText::new("Sin proyecto abierto.").color(theme::MUTED));
        return;
    }
    crate::vector_ui::toolbar(app, ui);
    crate::network_ui::toolbar(app, ui);
    let raster = active_raster(app);
    if let Some((id, r)) = &raster {
        let v = &mut app.terrain.view2d;
        if v.key != Some(*id) || v.tex.is_none() {
            v.tex = Some(build_texture_2d(ui.ctx(), r));
            v.key = Some(*id);
            v.fit_pending = true;
        }
    }
    let raster_bounds = raster.as_ref().map(|(_, r)| {
        let (a, b, c, d) = r.bounds();
        [a, b, c, d]
    });
    let extent = [
        raster_bounds,
        crate::vector_ui::extent(app),
        crate::network_ui::extent(app),
    ]
    .into_iter()
    .flatten()
    .reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    });
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(24, 25, 28));
    let Some(ext) = extent else {
        let msg = if app.terrain.active.is_some() {
            "Cargando terreno…"
        } else {
            "Sin datos. Terreno > Importar DEM, o Geometría > Importar DXF/DWG."
        };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            msg,
            egui::FontId::proportional(14.0),
            theme::MUTED,
        );
        return;
    };
    {
        let v = &mut app.terrain.view2d;
        if v.fit_pending {
            v.center = ((ext[0] + ext[2]) * 0.5, (ext[1] + ext[3]) * 0.5);
            v.scale = ((ext[2] - ext[0]) / rect.width() as f64)
                .max((ext[3] - ext[1]) / rect.height() as f64)
                .max(1e-3)
                * 1.05;
            v.fit_pending = false;
        }
        if let Some(hp) = resp.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let xf = MapXform {
                    rect,
                    center: v.center,
                    scale: v.scale,
                };
                let before = xf.to_world(hp);
                v.scale = (v.scale * (-scroll as f64 * 0.002).exp()).clamp(1e-3, 1e5);
                let xf = MapXform {
                    rect,
                    center: v.center,
                    scale: v.scale,
                };
                let after = xf.to_world(hp);
                v.center.0 += before[0] - after[0];
                v.center.1 += before[1] - after[1];
            }
        }
        if let (Some(tex), Some(b)) = (&v.tex, raster_bounds) {
            let xf = MapXform {
                rect,
                center: v.center,
                scale: v.scale,
            };
            let img_rect =
                egui::Rect::from_two_pos(xf.to_screen([b[0], b[3]]), xf.to_screen([b[2], b[1]]));
            painter.image(
                tex.id(),
                img_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }
    let xf = MapXform {
        rect,
        center: app.terrain.view2d.center,
        scale: app.terrain.view2d.scale,
    };
    crate::hydro_ui::paint_overlay(app, ui.ctx(), &painter, &xf);
    crate::surface_ui::paint_overlay(app, ui.ctx(), &painter, &xf);
    let network = crate::network_ui::editing(app);
    let consumed = if network {
        crate::vector_ui::paint(app, &painter, &xf);
        crate::network_ui::interact(app, ui, &resp, &xf)
    } else {
        crate::vector_ui::interact_and_paint(app, ui, &resp, &painter, &xf)
    };
    crate::network_ui::paint(app, &painter, &xf, resp.hover_pos());
    crate::network_ui::paint_legend(app, &painter, rect);
    crate::surface_ui::paint_legend(app, &painter, rect);
    let v = &mut app.terrain.view2d;
    let pan = resp.dragged_by(egui::PointerButton::Middle)
        || resp.dragged_by(egui::PointerButton::Secondary)
        || (resp.dragged_by(egui::PointerButton::Primary) && !consumed);
    if pan {
        let d = resp.drag_delta();
        v.center.0 -= d.x as f64 * v.scale;
        v.center.1 += d.y as f64 * v.scale;
    }
    if resp.double_clicked()
        && !consumed
        && !network
        && app.vector.tool == crate::vector_ui::Tool::Select
    {
        v.fit_pending = true;
    }
    // barra de escala
    let target_m = v.scale * 120.0;
    let mag = 10f64.powf(target_m.log10().floor());
    let nice = [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|k| k * mag)
        .rfind(|l| *l <= target_m)
        .unwrap_or(mag);
    let px = (nice / v.scale) as f32;
    let base = egui::pos2(rect.left() + 16.0, rect.bottom() - 18.0);
    let stroke = egui::Stroke::new(2.0, Color32::from_gray(230));
    painter.line_segment([base, base + Vec2::new(px, 0.0)], stroke);
    painter.line_segment([base, base - Vec2::new(0.0, 5.0)], stroke);
    painter.line_segment(
        [base + Vec2::new(px, 0.0), base + Vec2::new(px, -5.0)],
        stroke,
    );
    painter.text(
        base + Vec2::new(px + 6.0, -2.0),
        egui::Align2::LEFT_CENTER,
        format_len(nice),
        egui::FontId::monospace(11.0),
        Color32::from_gray(230),
    );
    painter.text(
        rect.right_top() + Vec2::new(-14.0, 12.0),
        egui::Align2::CENTER_CENTER,
        "N",
        egui::FontId::proportional(13.0),
        Color32::from_gray(200),
    );
    // lectura bajo el cursor
    if let Some(hp) = resp.hover_pos() {
        let [x, y] = xf.to_world(hp);
        let z = raster
            .as_ref()
            .and_then(|(_, r)| r.sample_bilinear(x, y))
            .map(|z| format!("{z:.3} m"))
            .unwrap_or("sin dato".into());
        let mut txt = format!("X {x:.3}   Y {y:.3}   Z {z}");
        if let Some(v) = crate::surface_ui::value_at(app, [x, y]) {
            txt = format!("{v}   {txt}");
        }
        let pos = egui::pos2(rect.right() - 8.0, rect.bottom() - 8.0);
        let galley =
            painter.layout_no_wrap(txt, egui::FontId::monospace(12.0), Color32::from_gray(235));
        let bg = egui::Rect::from_min_size(
            pos - galley.size() - Vec2::splat(4.0),
            galley.size() + Vec2::splat(8.0),
        );
        painter.rect_filled(bg, 2.0, Color32::from_black_alpha(170));
        painter.galley(bg.min + Vec2::splat(4.0), galley, Color32::WHITE);
    }
}

fn format_len(m: f64) -> String {
    if m >= 1000.0 {
        format!("{} km", m / 1000.0)
    } else {
        format!("{m} m")
    }
}

/// Vista 3D del terreno sobre wgpu.
pub(crate) fn view3d(app: &mut AppState, ui: &mut egui::Ui, rs: Option<&egui_wgpu::RenderState>) {
    if placeholder(app, ui) {
        return;
    }
    let Some(rs) = rs else {
        ui.label(
            RichText::new("Vista 3D no disponible: no hay dispositivo gráfico wgpu.")
                .color(theme::ERROR),
        );
        return;
    };
    let (id, r) = active_raster(app).expect("verificado");
    let v = &mut app.terrain.view3d;
    if v.key != Some(id) {
        let mesh = TerrainMesh::from_raster(&r, MAX_SIDE_3D);
        v.camera = OrbitCamera::framing(mesh.extent);
        v.camera.target.z = (mesh.z_range * 0.5) as f32;
        v.renderer = Some(TerrainRenderer::new(&rs.device, &mesh));
        v.mesh = Some(mesh);
        v.key = Some(id);
    }
    ui.horizontal(|ui| {
        ui.label("Exageración vertical");
        ui.add(
            egui::DragValue::new(&mut v.style.vertical_exaggeration)
                .range(0.1..=50.0)
                .speed(0.05)
                .suffix("×"),
        );
        ui.separator();
        ui.label("Curvas cada");
        ui.add(
            egui::DragValue::new(&mut v.style.contour_interval)
                .range(0.0..=1000.0)
                .speed(0.05)
                .suffix(" m"),
        );
        ui.separator();
        if ui.button("Encuadrar").clicked()
            && let Some(m) = &v.mesh
        {
            v.camera = OrbitCamera::framing(m.extent);
            v.camera.target.z = (m.z_range * 0.5) as f32;
        }
        if let Some(m) = &v.mesh
            && m.step > 1
        {
            ui.label(
                RichText::new(format!(
                    "Visualización submuestreada 1:{} (el cálculo usa la malla hidráulica)",
                    m.step
                ))
                .color(theme::MUTED),
            );
        }
    });
    let size = ui.available_size();
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    if resp.dragged_by(egui::PointerButton::Primary) {
        let d = resp.drag_delta();
        v.camera.orbit(-d.x * 0.008, d.y * 0.008);
    }
    if resp.dragged_by(egui::PointerButton::Secondary)
        || resp.dragged_by(egui::PointerButton::Middle)
    {
        let d = resp.drag_delta();
        v.camera.pan(d.x, d.y, rect.height());
    }
    if resp.hovered() {
        let s = ui.input(|i| i.smooth_scroll_delta.y);
        if s != 0.0 {
            v.camera.zoom((-s * 0.002).exp());
        }
    }
    let ppp = ui.ctx().pixels_per_point();
    let px = ((rect.width() * ppp) as u32, (rect.height() * ppp) as u32);
    let (Some(mesh), Some(renderer)) = (&v.mesh, &mut v.renderer) else {
        return;
    };
    let (view, recreated) = renderer.render(&rs.device, &rs.queue, px, &v.camera, &v.style, mesh);
    let mut egui_r = rs.renderer.write();
    match v.tex_id {
        Some(tid) if recreated => egui_r.update_egui_texture_from_wgpu_texture(
            &rs.device,
            view,
            eframe::wgpu::FilterMode::Linear,
            tid,
        ),
        Some(_) => {}
        None => {
            v.tex_id = Some(egui_r.register_native_texture(
                &rs.device,
                view,
                eframe::wgpu::FilterMode::Linear,
            ))
        }
    }
    drop(egui_r);
    let painter = ui.painter_at(rect);
    if let Some(tid) = v.tex_id {
        painter.image(
            tid,
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    v.hover = None;
    if let Some(hp) = resp.hover_pos() {
        let nx = (hp.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let ny = 1.0 - (hp.y - rect.top()) / rect.height() * 2.0;
        let ex = v.style.vertical_exaggeration;
        let mut cam = v.camera;
        cam.target.z *= ex;
        let (o, d) = cam.ray(nx, ny, rect.width() / rect.height().max(1.0));
        if let Some(p) = mesh.pick(o, d, ex) {
            v.hover = Some(mesh.to_world(p));
        }
    }
    if let Some((x, y, _)) = v.hover {
        // cota leída del DEM completo, no de la malla de visualización
        let z = r
            .sample_bilinear(x, y)
            .map(|z| format!("{z:.3} m"))
            .unwrap_or("sin dato".into());
        let txt = format!("X {x:.2}   Y {y:.2}   Z {z}");
        let galley =
            painter.layout_no_wrap(txt, egui::FontId::monospace(12.0), Color32::from_gray(235));
        let pos = egui::pos2(rect.right() - 8.0, rect.bottom() - 8.0);
        let bg = egui::Rect::from_min_size(
            pos - galley.size() - Vec2::splat(4.0),
            galley.size() + Vec2::splat(8.0),
        );
        painter.rect_filled(bg, 2.0, Color32::from_black_alpha(170));
        painter.galley(bg.min + Vec2::splat(4.0), galley, Color32::WHITE);
    }
    painter.text(
        rect.left_top() + Vec2::new(8.0, 8.0),
        egui::Align2::LEFT_TOP,
        "Izq: orbitar · Der/medio: desplazar · Rueda: zoom",
        egui::FontId::proportional(11.0),
        Color32::from_gray(170),
    );
}
