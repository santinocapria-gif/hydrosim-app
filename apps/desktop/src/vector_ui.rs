//! Interfaz de geometría vectorial: importación DXF/DWG, capas, dibujo y
//! edición de polígonos y líneas con referencia a objetos y deshacer/rehacer.

use crate::app::{AppState, Level};
use crate::edits::Item;
use crate::terrain_ui::{CrsPicker, MapXform};
use crate::theme;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use hs_cad::{CadDrawing, ImportOptions};
use hs_gis::Crs;
use hs_model::last_number;
use hs_model::surface::FeatureRef;
use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
use hs_vector::algo::{
    closest_on_segment, dist, length, point_in_ring, polygon_area, signed_area, triangulate,
};
use hs_vector::edit::History;
use hs_vector::snap::{Snap, SnapExclude, SnapKind, edges, snap};
use hs_vector::validate::validate;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use uuid::Uuid;

/// Tolerancia de referencia a objetos, en píxeles.
const SNAP_PX: f64 = 10.0;
/// Tolerancia para tomar un vértice con el cursor, en píxeles.
const GRAB_PX: f32 = 8.0;
/// Pares de vértices de hueco y contorno hasta los que se rellena un polígono.
const MAX_HOLE_CUTS: usize = 200_000;
/// Flecha máxima al discretizar arcos del CAD, en metros.
const ARC_TOL_M: f64 = 0.02;

pub(crate) fn class_color(c: FeatureClass) -> Color32 {
    match c {
        FeatureClass::Building => Color32::from_rgb(214, 96, 77),
        FeatureClass::Street => Color32::from_rgb(170, 170, 180),
        FeatureClass::Channel => Color32::from_rgb(70, 150, 230),
        FeatureClass::Breakline => Color32::from_rgb(240, 200, 60),
        FeatureClass::Boundary => Color32::from_rgb(120, 220, 120),
        FeatureClass::Section => Color32::from_rgb(255, 120, 170),
        FeatureClass::Detail => Color32::from_rgb(90, 210, 220),
        FeatureClass::Unclassified => Color32::from_rgb(185, 150, 210),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tool {
    Select,
    DrawPolygon,
    DrawLine,
    /// Tocar el terreno y ver por dónde baja una gota.
    Drop,
}

struct Drag {
    feature: u64,
    index: usize,
    to: [f64; 2],
}

struct CadModal {
    path: PathBuf,
    drawing: CadDrawing,
    crs: CrsPicker,
    scale: f64,
    layers: BTreeMap<String, (bool, FeatureClass)>,
}

enum Job {
    Read(PathBuf, Result<Box<CadDrawing>, String>),
}

/// Triángulo de relleno en coordenadas del CRS, con su color.
type FillTri = ([[f64; 2]; 3], Color32);

#[derive(Default)]
struct FillCache {
    revision: u64,
    /// Triángulos en coordenadas del CRS, por capa, con color.
    tris: HashMap<Uuid, Vec<FillTri>>,
}

pub(crate) struct VectorUi {
    pub(crate) active: Option<Uuid>,
    hidden: HashSet<Uuid>,
    pub(crate) tool: Tool,
    draw_class: FeatureClass,
    draft: Vec<[f64; 2]>,
    selection: Vec<u64>,
    drag: Option<Drag>,
    snapping: bool,
    history: History,
    /// Se incrementa con cada cambio de geometría (invalida cachés).
    revision: u64,
    fill: FillCache,
    modal: Option<CadModal>,
    jobs: Vec<Receiver<Job>>,
    pub(crate) busy: bool,
}

impl Default for VectorUi {
    fn default() -> Self {
        Self {
            active: None,
            hidden: HashSet::new(),
            tool: Tool::Select,
            draw_class: FeatureClass::Building,
            draft: Vec::new(),
            selection: Vec::new(),
            drag: None,
            snapping: true,
            history: History::default(),
            revision: 1,
            fill: FillCache::default(),
            modal: None,
            jobs: Vec::new(),
            busy: false,
        }
    }
}

fn layers(app: &AppState) -> &[VectorLayer] {
    app.open.as_ref().map_or(&[], |o| &o.project.vectors)
}

/// Capas visibles y un número que cambia con cada edición.
pub(crate) fn visible(app: &AppState) -> (u64, Vec<&VectorLayer>) {
    let v = &app.vector;
    let l = layers(app).iter().filter(|l| !v.hidden.contains(&l.id));
    (v.revision, l.collect())
}

/// Aplica `f` al historial y a la capa activa (préstamos disjuntos).
fn edit_active<R>(
    app: &mut AppState,
    f: impl FnOnce(&mut History, &mut VectorLayer) -> R,
) -> Option<R> {
    let id = app.vector.active?;
    let layer = app
        .open
        .as_mut()?
        .project
        .vectors
        .iter_mut()
        .find(|l| l.id == id)?;
    Some(f(&mut app.vector.history, layer))
}

fn mark_changed(app: &mut AppState) {
    app.vector.revision += 1;
    if let Some(o) = app.open.as_mut() {
        o.dirty = true;
    }
}

/// Extensión de todas las capas vectoriales visibles.
pub(crate) fn extent(app: &AppState) -> Option<[f64; 4]> {
    layers(app)
        .iter()
        .filter(|l| !app.vector.hidden.contains(&l.id))
        .filter_map(|l| l.bounds())
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
}

// ---------------------------------------------------------------- menú

pub(crate) fn menu(app: &mut AppState, ui: &mut egui::Ui) {
    let has = app.open.is_some();
    if ui
        .add_enabled(has, egui::Button::new("Importar DXF/DWG…"))
        .clicked()
        && let Some(path) = rfd::FileDialog::new()
            .set_title("Importar plano CAD")
            .add_filter("CAD", &["dxf", "dwg"])
            .pick_file()
    {
        start_read(app, path);
    }
    if ui
        .add_enabled(has, egui::Button::new("Nueva capa de dibujo"))
        .clicked()
    {
        new_draw_layer(app);
    }
    ui.separator();
    let undo = app
        .vector
        .history
        .undo_label()
        .map(|l| format!("Deshacer: {l}"));
    if ui
        .add_enabled(
            undo.is_some(),
            egui::Button::new(undo.unwrap_or("Deshacer".into())).shortcut_text("Ctrl+Z"),
        )
        .clicked()
    {
        undo_redo(app, true);
    }
    let redo = app
        .vector
        .history
        .redo_label()
        .map(|l| format!("Rehacer: {l}"));
    if ui
        .add_enabled(
            redo.is_some(),
            egui::Button::new(redo.unwrap_or("Rehacer".into())).shortcut_text("Ctrl+Y"),
        )
        .clicked()
    {
        undo_redo(app, false);
    }
}

fn new_draw_layer(app: &mut AppState) -> Option<Uuid> {
    let o = app.open.as_mut()?;
    let Some(def) = o.project.info.crs.clone() else {
        app.push_log(
            Level::Warn,
            "El proyecto no tiene CRS: importá un terreno o un CAD antes de dibujar.",
        );
        return None;
    };
    let crs = Crs::from_user_input(&def).ok();
    let n = last_number("Dibujo ", o.project.vectors.iter().map(|v| &v.name));
    let layer = VectorLayer::new(
        format!("Dibujo {}", n + 1),
        crs.as_ref().map_or(def.clone(), |c| c.label()),
        crs.map(|c| c.wkt).unwrap_or_default(),
    );
    let id = layer.id;
    o.project.vectors.push(layer);
    o.dirty = true;
    app.vector.active = Some(id);
    app.push_log(Level::Info, format!("Capa de dibujo creada en {def}"));
    Some(id)
}

/// Agrega una capa ya construida y la deja activa.
pub(crate) fn add_layer(app: &mut AppState, layer: VectorLayer) {
    let Some(o) = app.open.as_mut() else { return };
    app.vector.active = Some(layer.id);
    app.vector.selection.clear();
    o.project.vectors.push(layer);
    mark_changed(app);
}

/// Quita una capa y sus ediciones del historial.
pub(crate) fn remove_layer(app: &mut AppState, id: Uuid) {
    let Some(o) = app.open.as_mut() else { return };
    o.project.vectors.retain(|l| l.id != id);
    let v = &mut app.vector;
    v.history.forget(&id.to_string());
    v.hidden.remove(&id);
    if v.active == Some(id) {
        v.active = o.project.vectors.first().map(|l| l.id);
        v.selection.clear();
        v.drag = None;
    }
    mark_changed(app);
}

/// Polígonos seleccionados de la capa activa.
#[derive(Default)]
pub(crate) struct SelectedPolygons {
    pub(crate) layer: String,
    pub(crate) crs_wkt: String,
    /// Id del elemento y área neta en unidades² del CRS.
    pub(crate) items: Vec<(u64, f64)>,
}

/// Elementos seleccionados de la capa activa y si son polígonos.
pub(crate) fn selected_refs(app: &AppState) -> Vec<(FeatureRef, bool)> {
    let Some(l) = layers(app).iter().find(|l| app.vector.active == Some(l.id)) else {
        return Vec::new();
    };
    app.vector
        .selection
        .iter()
        .filter_map(|id| {
            let f = l.feature(*id)?;
            let r = FeatureRef {
                layer: l.id,
                feature: *id,
            };
            match f.geometry {
                Geometry::Point(_) => None,
                Geometry::LineString(_) => Some((r, false)),
                Geometry::Polygon { .. } => Some((r, true)),
            }
        })
        .collect()
}

pub(crate) fn selected_polygons(app: &AppState) -> SelectedPolygons {
    let Some(l) = layers(app).iter().find(|l| app.vector.active == Some(l.id)) else {
        return SelectedPolygons::default();
    };
    SelectedPolygons {
        layer: l.name.clone(),
        crs_wkt: l.crs_wkt.clone(),
        items: app
            .vector
            .selection
            .iter()
            .filter_map(|id| match &l.feature(*id)?.geometry {
                Geometry::Polygon { exterior, holes } => Some((*id, polygon_area(exterior, holes))),
                _ => None,
            })
            .collect(),
    }
}

pub(crate) fn undo_redo(app: &mut AppState, undo: bool) {
    let Some(o) = app.open.as_mut() else { return };
    let v = &mut app.vector;
    let r = if undo {
        v.history.undo(&mut o.project.vectors)
    } else {
        v.history.redo(&mut o.project.vectors)
    };
    if let Some(label) = r {
        v.drag = None;
        v.selection.retain(|id| {
            o.project
                .vectors
                .iter()
                .any(|l| l.features.iter().any(|f| f.id == *id))
        });
        let verb = if undo { "Deshecho" } else { "Rehecho" };
        app.push_log(Level::Info, format!("{verb}: {label}"));
        mark_changed(app);
    }
}

// ---------------------------------------------------------- importación

fn start_read(app: &mut AppState, path: PathBuf) {
    let (tx, rx) = channel();
    let p = path.clone();
    std::thread::spawn(move || {
        // La tolerancia de arcos se fija en unidades del dibujo; se asume
        // metros salvo que INSUNITS diga otra cosa (se corrige al leer).
        let r = hs_cad::read_cad(&p, ARC_TOL_M).and_then(|d| {
            match hs_cad::insunits_to_meters(d.insunits) {
                Some((_, m)) if (m - 1.0).abs() > 1e-12 => hs_cad::read_cad(&p, ARC_TOL_M / m),
                _ => Ok(d),
            }
        });
        let _ = tx.send(Job::Read(p, r.map(Box::new).map_err(|e| e.to_string())));
    });
    app.vector.jobs.push(rx);
    app.vector.busy = true;
    app.push_log(Level::Info, format!("Leyendo {}", path.display()));
}

pub(crate) fn poll(app: &mut AppState) {
    let mut done = Vec::new();
    app.vector.jobs.retain(|rx| match rx.try_recv() {
        Ok(j) => {
            done.push(j);
            false
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => true,
        Err(_) => false,
    });
    app.vector.busy = !app.vector.jobs.is_empty();
    for j in done {
        match j {
            Job::Read(path, Ok(drawing)) => {
                let scale = hs_cad::insunits_to_meters(drawing.insunits).map_or(1.0, |(_, m)| m);
                let layers = drawing
                    .layers
                    .keys()
                    .map(|k| (k.clone(), (true, hs_cad::guess_class(k))))
                    .collect();
                let crs_text = app
                    .open
                    .as_ref()
                    .and_then(|o| o.project.info.crs.clone())
                    .unwrap_or_default();
                app.vector.modal = Some(CadModal {
                    path,
                    drawing: *drawing,
                    crs: CrsPicker::with(&crs_text),
                    scale,
                    layers,
                });
            }
            Job::Read(path, Err(e)) => app.push_log(
                Level::Error,
                format!("No se pudo leer {}: {e}", path.display()),
            ),
        }
    }
}

pub(crate) fn modals(app: &mut AppState, ctx: &egui::Context) {
    let Some(mut m) = app.vector.modal.take() else {
        return;
    };
    let mut keep = true;
    let mut accept: Option<Crs> = None;
    egui::Window::new("Importar CAD")
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .show(ctx, |ui| {
            let d = &m.drawing;
            ui.label(format!("{}  ·  {}", m.path.display(), d.format));
            let units = hs_cad::insunits_to_meters(d.insunits)
                .map(|(n, _)| n.to_string())
                .unwrap_or_else(|| format!("sin unidad declarada (INSUNITS={})", d.insunits));
            ui.horizontal(|ui| {
                ui.label(format!("Unidades del dibujo: {units}. Escala a metros ×"));
                ui.add(
                    egui::DragValue::new(&mut m.scale)
                        .speed(0.001)
                        .range(1e-6..=1e6),
                );
            });
            ui.label(
                RichText::new(
                    "Un CAD no declara sistema de coordenadas: elegí en cuál están sus coordenadas (normalmente el del proyecto).",
                )
                .color(theme::MUTED),
            );
            let crs = m.crs.ui(ui);
            ui.separator();
            ui.label(RichText::new("Capas del dibujo").strong());
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    egui::Grid::new("cad_layers")
                        .num_columns(4)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.label("Importar");
                            ui.label("Capa");
                            ui.label("Polígonos / líneas / puntos");
                            ui.label("Clase");
                            ui.end_row();
                            for (name, (on, class)) in m.layers.iter_mut() {
                                ui.checkbox(on, "");
                                ui.label(name);
                                let s = &d.layers[name];
                                ui.label(format!("{} / {} / {}", s.polygons, s.lines, s.points));
                                egui::ComboBox::from_id_salt(("cls", name.as_str()))
                                    .selected_text(class.label())
                                    .show_ui(ui, |ui| {
                                        for c in FeatureClass::ALL {
                                            ui.selectable_value(class, c, c.label());
                                        }
                                    });
                                ui.end_row();
                            }
                        });
                });
            ui.label(
                RichText::new("La clase se sugiere por el nombre de la capa: revisala.")
                    .color(theme::MUTED),
            );
            if !d.skipped.is_empty() {
                let s: Vec<String> = d.skipped.iter().map(|(k, n)| format!("{n} {k}")).collect();
                ui.label(
                    RichText::new(format!("No se importan: {}", s.join(", "))).color(theme::WARN),
                );
            }
            for w in &d.warnings {
                ui.label(RichText::new(w).color(theme::WARN));
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(crs.is_some(), egui::Button::new("Importar"))
                    .clicked()
                {
                    accept = crs;
                }
                if ui.button("Cancelar").clicked() {
                    keep = false;
                }
            });
        });
    if let Some(crs) = accept {
        finish_import(app, m, crs);
    } else if keep {
        app.vector.modal = Some(m);
    }
}

fn finish_import(app: &mut AppState, m: CadModal, crs: Crs) {
    let Some(root) = app.open.as_ref().map(|o| o.store.root().to_path_buf()) else {
        return;
    };
    let opts = ImportOptions {
        scale: m.scale,
        layer_classes: m
            .layers
            .iter()
            .map(|(k, (on, c))| (k.clone(), on.then_some(*c)))
            .collect(),
    };
    let name = m
        .path
        .file_stem()
        .map_or("CAD".into(), |s| s.to_string_lossy().to_string());
    let mut layer = hs_cad::to_vector_layer(&m.drawing, &name, crs.label(), crs.wkt.clone(), &opts);
    layer.source_path = Some(m.path.display().to_string());
    match hs_cad::store_source(&root, &layer.id.to_string(), &m.path) {
        Ok(rel) => layer.source_copy = Some(rel),
        Err(e) => app.push_log(
            Level::Warn,
            format!("No se pudo copiar el CAD al proyecto: {e}"),
        ),
    }
    let def = crs.definition();
    let id = layer.id;
    let n = layer.features.len();
    let Some(o) = app.open.as_mut() else { return };
    let note = match &o.project.info.crs {
        None => {
            o.project.info.crs = Some(def);
            Some((
                Level::Info,
                format!("CRS del proyecto establecido: {}", crs.label()),
            ))
        }
        Some(p) if *p != def => Some((
            Level::Warn,
            format!(
                "'{name}' está en {}, distinto del CRS del proyecto ({p}). No se reproyecta.",
                crs.label()
            ),
        )),
        _ => None,
    };
    o.project.vectors.push(layer);
    app.vector.active = Some(id);
    app.vector.selection.clear();
    mark_changed(app);
    app.push_log(
        Level::Info,
        format!("CAD importado: {name} ({n} elementos)"),
    );
    if let Some((lv, t)) = note {
        app.push_log(lv, t);
    }
    app.terrain_fit();
}

// ---------------------------------------------------------- paneles

pub(crate) fn layers_panel(app: &mut AppState, ui: &mut egui::Ui) {
    ui.label(RichText::new("Geometría").strong());
    let ls = layers(app);
    if ls.is_empty() {
        ui.label(
            RichText::new("Sin capas. Geometría > Importar DXF/DWG o Nueva capa de dibujo.")
                .color(theme::MUTED),
        );
        return;
    }
    let mut set_active = None;
    let mut toggle = None;
    for l in ls {
        ui.horizontal(|ui| {
            let mut vis = !app.vector.hidden.contains(&l.id);
            if ui.checkbox(&mut vis, "").changed() {
                toggle = Some(l.id);
            }
            let r = ui.selectable_label(
                app.vector.active == Some(l.id),
                format!("{} ({})", l.name, l.features.len()),
            );
            if r.clicked() {
                set_active = Some(l.id);
            }
            r.on_hover_text(
                FeatureClass::ALL
                    .iter()
                    .map(|c| format!("{}: {}", c.label(), l.count(*c)))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        });
    }
    if let Some(id) = toggle
        && !app.vector.hidden.remove(&id)
    {
        app.vector.hidden.insert(id);
    }
    if let Some(id) = set_active {
        app.vector.active = Some(id);
        app.vector.selection.clear();
    }
}

pub(crate) fn properties(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(id) = app.vector.active else { return };
    let Some(l) = layers(app).iter().find(|l| l.id == id).cloned() else {
        return;
    };
    ui.separator();
    ui.label(RichText::new(format!("Capa vectorial: {}", l.name)).strong());
    crate::edits::remove_button(app, ui, Item::Vector(id));
    ui.label(format!("CRS: {}", l.crs_label));
    if let Some(s) = &l.source_path {
        ui.label(format!("Origen: {s}"));
    }
    if !l.import_report.is_empty() {
        egui::CollapsingHeader::new("Informe de importación").show(ui, |ui| {
            for r in &l.import_report {
                ui.label(r);
            }
        });
    }
    let sel: Vec<_> = l
        .features
        .iter()
        .filter(|f| app.vector.selection.contains(&f.id))
        .collect();
    if sel.is_empty() {
        ui.label(RichText::new("Ningún elemento seleccionado.").color(theme::MUTED));
        return;
    }
    ui.label(RichText::new(format!("{} elemento(s) seleccionado(s)", sel.len())).strong());
    let mut class = sel[0].class;
    let before = class;
    egui::ComboBox::from_label("Clase")
        .selected_text(class.label())
        .show_ui(ui, |ui| {
            for c in FeatureClass::ALL {
                ui.selectable_value(&mut class, c, c.label());
            }
        });
    if sel.len() == 1 {
        let f = sel[0];
        let n = f.geometry.vertices().count();
        ui.label(format!("{} · {n} vértices", f.geometry.kind_label()));
        match &f.geometry {
            Geometry::Polygon { exterior, holes } => {
                ui.label(format!("Área {:.2} m²", polygon_area(exterior, holes)));
            }
            Geometry::LineString(v) => {
                ui.label(format!("Longitud {:.2} m", length(v)));
            }
            Geometry::Point(_) => {}
        }
        if !f.source_layer.is_empty() {
            ui.label(format!("Capa CAD: {}", f.source_layer));
        }
        if f.has_z {
            ui.label("Z del origen conservada");
        }
        for i in validate(&f.geometry) {
            ui.label(RichText::new(format!("{i}")).color(theme::WARN));
        }
    }
    let ids: Vec<u64> = sel.iter().map(|f| f.id).collect();
    if class != before {
        edit_active(app, |h, l| h.set_class(l, &ids, class));
        mark_changed(app);
    }
    if ui.button("Borrar seleccionados (Supr)").clicked() {
        delete_selection(app);
    }
}

fn delete_selection(app: &mut AppState) {
    let ids = std::mem::take(&mut app.vector.selection);
    if ids.is_empty() {
        return;
    }
    let Some(id) = app.vector.active else { return };
    let Some(o) = app.open.as_mut() else { return };
    if let Some(layer) = o.project.vectors.iter_mut().find(|l| l.id == id) {
        app.vector.history.delete(layer, &ids);
    }
    mark_changed(app);
}

// ---------------------------------------------------------- vista 2D

/// Barra de herramientas sobre la vista 2D.
pub(crate) fn toolbar(app: &mut AppState, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let network = crate::network_ui::editing(app);
        let v = &mut app.vector;
        let prev = v.tool;
        for (t, name) in [
            (Tool::Select, "Seleccionar"),
            (Tool::DrawPolygon, "Polígono"),
            (Tool::DrawLine, "Línea"),
            (Tool::Drop, "Gota"),
        ] {
            if ui
                .selectable_label(!network && v.tool == t, name)
                .clicked()
            {
                v.tool = t;
                app.network.tool = crate::network_ui::Tool::Off;
            }
        }
        if v.tool != prev {
            v.draft.clear();
            v.drag = None;
        }
        if matches!(v.tool, Tool::DrawPolygon | Tool::DrawLine) {
            egui::ComboBox::from_id_salt("draw_class")
                .selected_text(v.draw_class.label())
                .show_ui(ui, |ui| {
                    for c in FeatureClass::ALL {
                        ui.selectable_value(&mut v.draw_class, c, c.label());
                    }
                });
        }
        ui.checkbox(&mut v.snapping, "Referencia a objetos");
        ui.separator();
        let hint = match v.tool {
            _ if network => "",
            Tool::Select => {
                "Clic: seleccionar · Mayús: agregar · arrastrar vértice: mover · Ctrl+clic en arista: insertar vértice · Supr: borrar"
            }
            Tool::Drop => "Clic en el terreno: ver por dónde baja una gota · Esc: borrar",
            _ => "Clic: vértice · Enter o doble clic: terminar · Retroceso: quitar último · Esc: cancelar",
        };
        ui.label(RichText::new(hint).color(theme::MUTED).small());
    });
}

/// Interacción y dibujo de la geometría sobre la vista 2D. Devuelve `true`
/// si consumió el arrastre con el botón principal (no hay que desplazar).
pub(crate) fn interact_and_paint(
    app: &mut AppState,
    ui: &egui::Ui,
    resp: &egui::Response,
    painter: &egui::Painter,
    xf: &MapXform,
) -> bool {
    let hover = resp.hover_pos().map(|p| xf.to_world(p));
    let tol = SNAP_PX * xf.scale;
    let keys = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Escape),
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Backspace),
            i.key_pressed(egui::Key::Delete),
            i.modifiers,
        )
    });
    let typing = ui.ctx().text_edit_focused();
    let (esc, enter, back, del, mods) = keys;

    if del && !typing && app.vector.tool == Tool::Select {
        delete_selection(app);
    }

    // Referencia a objetos bajo el cursor.
    let snapped: Option<Snap> = match (hover, app.vector.snapping && app.vector.tool != Tool::Drop)
    {
        (Some(h), true) => {
            let visible: Vec<&VectorLayer> = layers(app)
                .iter()
                .filter(|l| !app.vector.hidden.contains(&l.id))
                .collect();
            let exclude = app.vector.drag.as_ref().and_then(|d| {
                Some(SnapExclude {
                    layer: visible
                        .iter()
                        .position(|l| app.vector.active == Some(l.id))?,
                    feature: d.feature,
                    vertex: d.index,
                })
            });
            let mut s = snap(&visible, h, tol, exclude);
            // También a los vértices del borrador en curso.
            if s.is_none_or(|s| s.kind != SnapKind::Vertex)
                && let Some(p) = app.vector.draft.iter().find(|p| dist(**p, h) <= tol)
            {
                s = Some(Snap {
                    point: *p,
                    kind: SnapKind::Vertex,
                    feature: 0,
                    index: 0,
                });
            }
            s
        }
        _ => None,
    };
    let cursor = snapped.map(|s| s.point).or(hover);

    let mut consumed = false;
    match app.vector.tool {
        Tool::DrawPolygon | Tool::DrawLine => {
            consumed = true;
            let polygon = app.vector.tool == Tool::DrawPolygon;
            if esc && !typing {
                app.vector.draft.clear();
            }
            if back && !typing {
                app.vector.draft.pop();
            }
            if resp.clicked()
                && let Some(c) = cursor
            {
                let first_closes =
                    polygon && app.vector.draft.len() >= 3 && dist(c, app.vector.draft[0]) <= tol;
                if first_closes {
                    finish_draft(app);
                } else if (app.vector.draft.last()).is_none_or(|l| dist(*l, c) > 2.0 * xf.scale) {
                    // El segundo clic de un doble clic no agrega otro vértice.
                    app.vector.draft.push(c);
                }
            }
            if (resp.double_clicked() || (enter && !typing)) && !app.vector.draft.is_empty() {
                finish_draft(app);
            }
        }
        Tool::Drop => {
            if esc && !typing {
                app.terrain.drop.clear();
            }
            if resp.clicked()
                && let Some(h) = hover
            {
                crate::drop_ui::release(app, h);
            }
        }
        Tool::Select => {
            if esc && !typing {
                app.vector.selection.clear();
            }
            // Arrastre de vértice de un elemento seleccionado.
            if resp.drag_started_by(egui::PointerButton::Primary)
                && let Some(p) = resp.interact_pointer_pos()
                && let Some((fid, idx)) = grab_vertex(app, xf, p)
            {
                app.vector.drag = Some(Drag {
                    feature: fid,
                    index: idx,
                    to: xf.to_world(p),
                });
            }
            if let Some(d) = app.vector.drag.as_mut() {
                consumed = true;
                if let Some(c) = cursor {
                    d.to = c;
                }
                if resp.drag_stopped() {
                    let d = app.vector.drag.take().expect("hay arrastre");
                    if edit_active(app, |h, l| h.move_vertex(l, d.feature, d.index, d.to))
                        == Some(true)
                    {
                        mark_changed(app);
                    }
                }
            } else if resp.clicked()
                && let Some(h) = hover
            {
                if mods.command {
                    insert_vertex_at(app, xf, h, cursor.unwrap_or(h));
                } else {
                    let hit = pick(app, xf, h);
                    let sel = &mut app.vector.selection;
                    match (hit, mods.shift) {
                        (Some(id), true) => {
                            if let Some(i) = sel.iter().position(|x| *x == id) {
                                sel.remove(i);
                            } else {
                                sel.push(id);
                            }
                        }
                        (Some(id), false) => *sel = vec![id],
                        (None, false) => sel.clear(),
                        (None, true) => {}
                    }
                }
            }
        }
    }

    paint(app, painter, xf);

    // Borrador y marcador de referencia.
    let v = &app.vector;
    if !v.draft.is_empty() {
        let col = class_color(v.draw_class);
        let mut pts: Vec<egui::Pos2> = v.draft.iter().map(|p| xf.to_screen(*p)).collect();
        if let Some(c) = cursor {
            pts.push(xf.to_screen(c));
        }
        if v.tool == Tool::DrawPolygon && pts.len() >= 3 {
            painter.add(egui::Shape::closed_line(pts.clone(), Stroke::new(2.0, col)));
        } else {
            painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.0, col)));
        }
        for p in &pts[..v.draft.len()] {
            painter.circle_filled(*p, 3.5, col);
        }
    }
    if let Some(s) = snapped {
        let p = xf.to_screen(s.point);
        let c = Color32::from_rgb(255, 230, 0);
        match s.kind {
            SnapKind::Vertex => {
                painter.rect_stroke(
                    egui::Rect::from_center_size(p, Vec2::splat(10.0)),
                    0.0,
                    Stroke::new(1.5, c),
                    egui::StrokeKind::Middle,
                );
            }
            SnapKind::Edge => {
                let d = 5.0;
                painter.line_segment(
                    [p - Vec2::splat(d), p + Vec2::splat(d)],
                    Stroke::new(1.5, c),
                );
                painter.line_segment(
                    [p + Vec2::new(-d, d), p + Vec2::new(d, -d)],
                    Stroke::new(1.5, c),
                );
            }
        }
    }
    consumed
}

fn finish_draft(app: &mut AppState) {
    let draft = std::mem::take(&mut app.vector.draft);
    let polygon = app.vector.tool == Tool::DrawPolygon;
    let pts: Vec<[f64; 3]> = draft.iter().map(|p| [p[0], p[1], 0.0]).collect();
    let geometry = if polygon {
        Geometry::Polygon {
            exterior: pts,
            holes: Vec::new(),
        }
    } else {
        Geometry::LineString(pts)
    };
    let issues = validate(&geometry);
    if !issues.is_empty() {
        let t: Vec<String> = issues.iter().map(|i| i.to_string()).collect();
        app.push_log(
            Level::Warn,
            format!("No se agregó el elemento: {}", t.join("; ")),
        );
        app.vector.draft = draft; // se conserva para corregirlo
        return;
    }
    if app.vector.active.is_none() && new_draw_layer(app).is_none() {
        app.vector.draft = draft;
        return;
    }
    let class = app.vector.draw_class;
    let label = if polygon {
        "Dibujar polígono"
    } else {
        "Dibujar línea"
    };
    let Some(id) = app.vector.active else { return };
    // Lo recién dibujado tiene que verse.
    app.vector.hidden.remove(&id);
    let Some(o) = app.open.as_mut() else { return };
    if let Some(layer) = o.project.vectors.iter_mut().find(|l| l.id == id) {
        let fid = app.vector.history.add(layer, class, geometry, label);
        app.vector.selection = vec![fid];
    }
    mark_changed(app);
}

/// Vértice de un elemento seleccionado bajo el cursor.
fn grab_vertex(app: &AppState, xf: &MapXform, p: egui::Pos2) -> Option<(u64, usize)> {
    let id = app.vector.active?;
    let l = layers(app).iter().find(|l| l.id == id)?;
    let mut best: Option<(f32, u64, usize)> = None;
    for f in l
        .features
        .iter()
        .filter(|f| app.vector.selection.contains(&f.id))
    {
        for (i, v) in f.geometry.vertices().enumerate() {
            let d = xf.to_screen([v[0], v[1]]).distance(p);
            if d <= GRAB_PX && best.is_none_or(|b| d < b.0) {
                best = Some((d, f.id, i));
            }
        }
    }
    best.map(|b| (b.1, b.2))
}

/// Inserta un vértice en la arista más cercana de un elemento seleccionado.
fn insert_vertex_at(app: &mut AppState, xf: &MapXform, h: [f64; 2], at: [f64; 2]) {
    let Some(id) = app.vector.active else { return };
    let tol = SNAP_PX * xf.scale;
    let mut best: Option<(f64, u64, usize)> = None;
    if let Some(l) = layers(app).iter().find(|l| l.id == id) {
        for f in l
            .features
            .iter()
            .filter(|f| app.vector.selection.contains(&f.id))
        {
            let verts: Vec<_> = f.geometry.vertices().copied().collect();
            for (i, j) in edges(&f.geometry) {
                let (q, _) = closest_on_segment(h, verts[i], verts[j]);
                let d = dist(q, h);
                if d <= tol && best.is_none_or(|b| d < b.0) {
                    best = Some((d, f.id, i));
                }
            }
        }
    }
    if let Some((_, fid, i)) = best
        && edit_active(app, |h, l| h.insert_vertex(l, fid, i, at)) == Some(true)
    {
        mark_changed(app);
    }
}

/// Elemento de la capa activa bajo el cursor (polígono más chico que lo
/// contiene, o línea/punto a menos de 6 px).
fn pick(app: &AppState, xf: &MapXform, h: [f64; 2]) -> Option<u64> {
    let id = app.vector.active?;
    if app.vector.hidden.contains(&id) {
        return None;
    }
    let l = layers(app).iter().find(|l| l.id == id)?;
    let tol = 6.0 * xf.scale;
    let mut line_hit: Option<(f64, u64)> = None;
    let mut poly_hit: Option<(f64, u64)> = None;
    for f in &l.features {
        match &f.geometry {
            Geometry::Point(p) => {
                let d = dist([p[0], p[1]], h);
                if d <= tol && line_hit.is_none_or(|b| d < b.0) {
                    line_hit = Some((d, f.id));
                }
            }
            Geometry::LineString(v) => {
                for w in v.windows(2) {
                    let d = dist(closest_on_segment(h, w[0], w[1]).0, h);
                    if d <= tol && line_hit.is_none_or(|b| d < b.0) {
                        line_hit = Some((d, f.id));
                    }
                }
            }
            Geometry::Polygon { exterior, .. } => {
                if point_in_ring(h, exterior) {
                    let a = signed_area(exterior).abs();
                    if poly_hit.is_none_or(|b| a < b.0) {
                        poly_hit = Some((a, f.id));
                    }
                }
            }
        }
    }
    line_hit.or(poly_hit).map(|x| x.1)
}

fn rebuild_fill(app: &mut AppState) {
    let mut tris = HashMap::new();
    for l in layers(app) {
        let mut out = Vec::new();
        for f in &l.features {
            if let Geometry::Polygon { exterior, holes } = &f.geometry {
                // Unir muchos huecos es lento: queda el contorno, sin relleno.
                let inner: usize = holes.iter().map(Vec::len).sum();
                if inner * exterior.len() > MAX_HOLE_CUTS {
                    continue;
                }
                let c = class_color(f.class).gamma_multiply(0.35);
                let t = triangulate(exterior, holes);
                out.extend(t.into_iter().map(|t| (t.map(|v| [v[0], v[1]]), c)));
            }
        }
        tris.insert(l.id, out);
    }
    app.vector.fill = FillCache {
        revision: app.vector.revision,
        tris,
    };
}

pub(crate) fn paint(app: &mut AppState, painter: &egui::Painter, xf: &MapXform) {
    if app.vector.fill.revision != app.vector.revision {
        rebuild_fill(app);
    }
    let view = xf.world_rect();
    let visible =
        |b: [f64; 4]| b[2] >= view[0] && b[0] <= view[2] && b[3] >= view[1] && b[1] <= view[3];
    let over_map = crate::surface_ui::map_visible(app);
    let v = &app.vector;
    for l in layers(app).iter().filter(|l| !v.hidden.contains(&l.id)) {
        let active = v.active == Some(l.id);
        // Relleno (un solo mesh por capa). Sobre un mapa de resultados
        // alteraría los colores de la escala: quedan sólo los contornos.
        if let Some(tris) = v.fill.tris.get(&l.id).filter(|_| !over_map) {
            let mut mesh = egui::Mesh::default();
            for (t, c) in tris {
                let b = [
                    t[0][0].min(t[1][0]).min(t[2][0]),
                    t[0][1].min(t[1][1]).min(t[2][1]),
                    t[0][0].max(t[1][0]).max(t[2][0]),
                    t[0][1].max(t[1][1]).max(t[2][1]),
                ];
                if !visible(b) {
                    continue;
                }
                let i = mesh.vertices.len() as u32;
                for p in t {
                    mesh.colored_vertex(xf.to_screen(*p), *c);
                }
                mesh.add_triangle(i, i + 1, i + 2);
            }
            painter.add(egui::Shape::mesh(mesh));
        }
        let mut lines = egui::Mesh::default();
        for f in &l.features {
            if f.geometry.bounds().is_some_and(|b| !visible(b)) {
                continue;
            }
            let selected = active && v.selection.contains(&f.id);
            let mut col = class_color(f.class);
            if !active {
                col = col.gamma_multiply(0.6);
            }
            let stroke = if selected {
                Stroke::new(2.5, Color32::WHITE)
            } else {
                Stroke::new(1.3, col)
            };
            // Vértice arrastrado: vista previa.
            let moved = |i: usize, p: &[f64; 3]| match &v.drag {
                Some(d) if selected && d.feature == f.id && d.index == i => d.to,
                _ => [p[0], p[1]],
            };
            let mut k = 0usize;
            let mut ring = |pts: &[[f64; 3]], closed: bool| {
                // Se descartan puntos a menos de medio píxel del anterior.
                let mut s: Vec<egui::Pos2> = Vec::with_capacity(pts.len());
                for p in pts {
                    let q = xf.to_screen(moved(k, p));
                    k += 1;
                    if s.last().is_none_or(|l: &egui::Pos2| l.distance(q) >= 0.5) {
                        s.push(q);
                    }
                }
                if s.len() < 2 {
                    if let Some(q) = s.first() {
                        painter.circle_filled(*q, 0.75, stroke.color);
                    }
                    return;
                }
                if selected {
                    for q in &s {
                        painter.rect_filled(
                            egui::Rect::from_center_size(*q, Vec2::splat(6.0)),
                            0.0,
                            Color32::WHITE,
                        );
                    }
                }
                // Segmentos sueltos, sin uniones: el teselado de trazos de
                // egui genera ingletes enormes en giros de casi 180° (rayas
                // que cruzaban toda la vista con planos reales).
                for w in s.windows(2) {
                    push_segment(&mut lines, w[0], w[1], stroke);
                }
                if closed && s.len() > 2 {
                    push_segment(&mut lines, s[s.len() - 1], s[0], stroke);
                }
            };
            match &f.geometry {
                Geometry::Point(p) => {
                    painter.circle_filled(xf.to_screen([p[0], p[1]]), 3.0, stroke.color);
                }
                Geometry::LineString(pts) => ring(pts, false),
                Geometry::Polygon { exterior, holes } => {
                    ring(exterior, true);
                    for h in holes {
                        ring(h, true);
                    }
                }
            }
        }
        painter.add(egui::Shape::mesh(lines));
    }
}

/// Agrega un segmento como cuadrilátero (sin uniones ni ingletes).
pub(crate) fn push_segment(mesh: &mut egui::Mesh, a: egui::Pos2, b: egui::Pos2, stroke: Stroke) {
    let d = b - a;
    let len = d.length();
    if len < 1e-3 {
        return;
    }
    let n = Vec2::new(-d.y, d.x) / len * (stroke.width * 0.5);
    let i = mesh.vertices.len() as u32;
    for p in [a + n, a - n, b - n, b + n] {
        mesh.colored_vertex(p, stroke.color);
    }
    mesh.add_triangle(i, i + 1, i + 2);
    mesh.add_triangle(i, i + 2, i + 3);
}
