//! Interfaz de la red de drenaje: dibujo sobre la vista 2D, edición de
//! elementos, importación y exportación `.inp`, y resultados por elemento.

use crate::app::{AppState, Level};
use crate::edits::Item;
use crate::hydro_ui::{dirty, muted, unit_drag};
use crate::surface_ui::{combo, line_plot, series_editor};
use crate::terrain_ui::{CrsPicker, MapXform, active_raster};
use crate::theme;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use hs_gis::Crs;
use hs_model::last_number;
use hs_model::network::*;
use hs_model::surface::TimeSeries;
use hs_simulation::results::{EXCHANGE_FILE, FLOWS_FILE, LEVELS_FILE, Table};
use hs_simulation::{NetworkSummary, Run, inp};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Tolerancia para tomar un elemento con el cursor (píxeles).
const PICK_PX: f32 = 9.0;
/// Estados que se pueden deshacer.
const HISTORY: usize = 100;
/// Cambios seguidos sobre un mismo elemento cuentan como uno.
const COALESCE: Duration = Duration::from_millis(1200);
/// Metros por píxel desde los que se escriben los nombres.
const NAMES_SCALE: f64 = 0.35;
/// Llenado desde el que se avisa y desde el que se considera en carga.
const FULL: [f64; 2] = [0.8, 0.99];

pub(crate) const NODE: Color32 = Color32::from_rgb(235, 235, 240);
pub(crate) const LINK: Color32 = Color32::from_rgb(80, 190, 200);
pub(crate) const INLET: Color32 = Color32::from_rgb(240, 200, 90);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Tool {
    /// La vista 2D edita la geometría, no la red.
    #[default]
    Off,
    Select,
    Chamber,
    Basin,
    Outfall,
    Inlet,
    Link,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Group {
    #[default]
    Nodes,
    Links,
    Inlets,
}

struct ImportModal {
    path: PathBuf,
    text: String,
    crs: CrsPicker,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct NetworkUi {
    active: Option<Uuid>,
    pub(crate) tool: Tool,
    selected: Option<u32>,
    link_from: Option<u32>,
    drag: Option<(u32, [f64; 2])>,
    hidden: bool,
    group: Group,
    filter: String,
    /// Nombre en edición: sólo se aplica si es válido.
    rename: Option<(u32, String)>,
    undo: Vec<Network>,
    redo: Vec<Network>,
    last_edit: Option<(u32, Instant)>,
    modal: Option<ImportModal>,
    /// Tabla de la corrida mostrada.
    table: Option<(PathBuf, &'static str, Table)>,
    result_group: Group,
    result_name: String,
    plain_colors: bool,
}

/// Si la vista 2D está editando la red.
pub(crate) fn editing(app: &AppState) -> bool {
    app.network.tool != Tool::Off
}

fn current(app: &AppState) -> Option<&Network> {
    let p = &app.open.as_ref()?.project;
    p.networks
        .iter()
        .find(|n| Some(n.id) == app.network.active)
        .or(p.networks.first())
}

/// Red a dibujar, si no está oculta.
pub(crate) fn visible(app: &AppState) -> Option<&Network> {
    current(app).filter(|_| !app.network.hidden)
}

pub(crate) fn is_hidden(app: &AppState) -> bool {
    app.network.hidden
}

/// Reemplaza la red por una versión editada y guarda la anterior. `key` es el
/// elemento que cambió, para juntar un arrastre en un solo paso.
fn commit(app: &mut AppState, new: Network, key: u32) {
    let Some(o) = app.open.as_mut() else { return };
    let Some(n) = o.project.networks.iter_mut().find(|n| n.id == new.id) else {
        return;
    };
    let old = std::mem::replace(n, new);
    let u = &mut app.network;
    let same = u
        .last_edit
        .is_some_and(|(k, t)| k == key && k != 0 && t.elapsed() < COALESCE);
    if !same {
        u.undo.push(old);
        if u.undo.len() > HISTORY {
            u.undo.remove(0);
        }
    }
    u.redo.clear();
    u.last_edit = Some((key, Instant::now()));
    dirty(app);
}

pub(crate) fn undo_redo(app: &mut AppState, undo: bool) {
    let u = &mut app.network;
    let (from, to) = if undo {
        (&mut u.undo, &mut u.redo)
    } else {
        (&mut u.redo, &mut u.undo)
    };
    let Some(state) = from.pop() else { return };
    let nets = app.open.as_mut().map(|o| &mut o.project.networks);
    let Some(n) = nets.and_then(|v| v.iter_mut().find(|n| n.id == state.id)) else {
        return;
    };
    to.push(std::mem::replace(n, state));
    u.last_edit = None;
    (u.drag, u.link_from, u.rename) = (None, None, None);
    if u.selected.is_some_and(|id| !exists(n, id)) {
        u.selected = None;
    }
    dirty(app);
}

fn exists(n: &Network, id: u32) -> bool {
    n.nodes.iter().any(|k| k.id == id)
        || n.links.iter().any(|k| k.id == id)
        || n.inlets.iter().any(|k| k.id == id)
}

fn select(app: &mut AppState, id: Option<u32>) {
    let found = id.and_then(|id| {
        let n = current(app)?;
        let node = n.nodes.iter().find(|k| k.id == id);
        let link = n.links.iter().find(|k| k.id == id);
        let inlet = n.inlets.iter().find(|k| k.id == id);
        node.map(|k| (Group::Nodes, k.name.clone()))
            .or(link.map(|k| (Group::Links, k.name.clone())))
            .or(inlet.map(|k| (Group::Inlets, k.name.clone())))
    });
    let u = &mut app.network;
    u.selected = id;
    u.rename = None;
    if let Some((g, name)) = found {
        u.group = g;
        (u.result_group, u.result_name) = (g, name);
    }
}

fn delete_selected(app: &mut AppState) {
    let (Some(id), Some(mut n)) = (app.network.selected, current(app).cloned()) else {
        return;
    };
    n.remove(id);
    commit(app, n, 0);
    app.network.selected = None;
    app.network.link_from = None;
}

pub(crate) fn extent(app: &AppState) -> Option<[f64; 4]> {
    current(app)
        .filter(|_| !app.network.hidden)
        .and_then(Network::bounds)
}

/// Cota del terreno activo en un punto.
fn ground(app: &AppState, p: [f64; 2]) -> Option<f64> {
    active_raster(app).and_then(|(_, r)| r.sample_bilinear(p[0], p[1]))
}

// ------------------------------------------------------- redes del proyecto

fn new_network(app: &mut AppState) {
    let Some(o) = app.open.as_mut() else { return };
    let crs = o
        .project
        .info
        .crs
        .as_deref()
        .and_then(|c| Crs::from_user_input(c).ok());
    let Some(crs) = crs else {
        app.push_log(
            Level::Warn,
            "El proyecto no tiene CRS: importá un terreno antes de dibujar la red.",
        );
        return;
    };
    let last = last_number("Red ", o.project.networks.iter().map(|n| &n.name));
    let n = Network::new(format!("Red {}", last + 1), crs.label(), crs.wkt);
    app.network.active = Some(n.id);
    o.project.networks.push(n);
    select(app, None);
    dirty(app);
}

pub(crate) fn remove_network(app: &mut AppState, id: Uuid) {
    let Some(o) = app.open.as_mut() else { return };
    o.project.networks.retain(|n| n.id != id);
    app.network = NetworkUi::default();
    dirty(app);
}

pub(crate) fn menu(app: &mut AppState, ui: &mut egui::Ui) {
    let has = app.open.is_some();
    if ui
        .add_enabled(has, egui::Button::new("Nueva red"))
        .clicked()
    {
        new_network(app);
    }
    if ui
        .add_enabled(has, egui::Button::new("Importar red SWMM (.inp)…"))
        .clicked()
    {
        import_dialog(app);
    }
    let any = current(app).is_some();
    if ui
        .add_enabled(any, egui::Button::new("Exportar red a .inp…"))
        .clicked()
    {
        export_dialog(app);
    }
}

fn import_dialog(app: &mut AppState) {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Importar red SWMM en unidades métricas")
        .add_filter("SWMM", &["inp"])
        .pick_file()
    else {
        return;
    };
    match inp::read_text(&path) {
        Ok(text) => {
            let crs = app.open.as_ref().and_then(|o| o.project.info.crs.clone());
            app.network.modal = Some(ImportModal {
                path,
                text,
                crs: CrsPicker::with(&crs.unwrap_or_default()),
                error: None,
            });
        }
        Err(e) => app.push_log(
            Level::Error,
            format!("No se pudo leer {}: {e}", path.display()),
        ),
    }
}

fn export_dialog(app: &mut AppState) {
    let Some(n) = current(app).cloned() else {
        return;
    };
    let text = match inp::write(&n, &inp::InpOptions::standalone(6.0 * 3600.0)) {
        Ok(t) => t,
        Err(e) => {
            app.push_log(Level::Error, format!("La red no se puede exportar: {e}"));
            return;
        }
    };
    let Some(path) = rfd::FileDialog::new()
        .set_title("Exportar red")
        .set_file_name(format!("{}.inp", n.name))
        .add_filter("SWMM", &["inp"])
        .save_file()
    else {
        return;
    };
    match std::fs::write(&path, text) {
        Ok(()) => app.push_log(Level::Info, format!("Red exportada: {}", path.display())),
        Err(e) => app.push_log(Level::Error, format!("No se pudo exportar: {e}")),
    }
}

pub(crate) fn modals(app: &mut AppState, ctx: &egui::Context) {
    let Some(mut m) = app.network.modal.take() else {
        return;
    };
    let (mut accept, mut keep) = (None, true);
    egui::Window::new("Importar red SWMM")
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(m.path.display().to_string());
            ui.label(muted(
                "Un .inp no declara sistema de coordenadas: elegí en cuál está (normalmente el del proyecto).",
            ));
            let crs = m.crs.ui(ui);
            if let Some(e) = &m.error {
                ui.colored_label(theme::ERROR, e);
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(crs.is_some(), egui::Button::new("Importar"))
                    .clicked()
                {
                    accept = crs;
                }
                keep = !ui.button("Cancelar").clicked();
            });
        });
    if let Some(crs) = accept {
        let name = m
            .path
            .file_stem()
            .map_or("Red".into(), |s| s.to_string_lossy().to_string());
        match inp::read(&m.text, &name, crs.label(), crs.wkt.clone()) {
            Ok(n) => {
                adopt(app, n, &crs);
                keep = false;
            }
            Err(e) => m.error = Some(e.to_string()),
        }
    }
    if keep {
        app.network.modal = Some(m);
    }
}

fn adopt(app: &mut AppState, n: Network, crs: &Crs) {
    let Some(o) = app.open.as_mut() else { return };
    let def = crs.definition();
    let note = match &o.project.info.crs {
        Some(p) if *p != def => Some(format!(
            "La red está en {}, distinto del CRS del proyecto ({p}). En la Vista 2D no se reproyecta; en la simulación, sí.",
            crs.label()
        )),
        Some(_) => None,
        None => {
            o.project.info.crs = Some(def);
            None
        }
    };
    let text = format!(
        "Red importada: {} ({} nodos, {} enlaces, {} sumideros)",
        n.name,
        n.nodes.len(),
        n.links.len(),
        n.inlets.len()
    );
    let report = n.import_report.clone();
    app.network.active = Some(n.id);
    o.project.networks.push(n);
    select(app, None);
    dirty(app);
    app.push_log(Level::Info, text);
    for t in report.into_iter().chain(note) {
        app.push_log(Level::Warn, format!("Red: {t}"));
    }
    app.terrain_fit();
}

// ------------------------------------------------------------------- panel

pub(crate) fn layers_panel(app: &mut AppState, ui: &mut egui::Ui) {
    ui.label(RichText::new("Red de drenaje").strong());
    let items: Vec<_> = app.open.as_ref().map_or(Vec::new(), |o| {
        let nets = o.project.networks.iter();
        nets.map(|n| (n.id, format!("{} ({})", n.name, n.nodes.len())))
            .collect()
    });
    if items.is_empty() {
        ui.label(muted("Sin red. Red > Nueva red o Importar .inp."));
        return;
    }
    let mut show = !app.network.hidden;
    if ui.checkbox(&mut show, "Mostrar en la Vista 2D").changed() {
        app.network.hidden = !show;
        app.network.tool = Tool::Off;
    }
    network_list(app, ui, &items);
}

fn network_list(app: &mut AppState, ui: &mut egui::Ui, items: &[(Uuid, String)]) {
    let now = current(app).map(|n| n.id);
    for (id, name) in items {
        if ui.selectable_label(now == Some(*id), name).clicked() && now != Some(*id) {
            app.network = NetworkUi {
                active: Some(*id),
                hidden: app.network.hidden,
                ..Default::default()
            };
        }
    }
}

pub(crate) fn panel(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(o) = app.open.as_ref() else {
        ui.label(muted("Sin proyecto abierto."));
        return;
    };
    let items: Vec<_> = o
        .project
        .networks
        .iter()
        .map(|n| (n.id, n.name.clone()))
        .collect();
    ui.horizontal_wrapped(|ui| {
        network_list(app, ui, &items);
        menu(app, ui);
    });
    let Some(net) = current(app).cloned() else {
        return;
    };
    ui.separator();
    let mut new = net.clone();
    ui.horizontal_wrapped(|ui| {
        ui.label("Nombre");
        ui.add_sized([200.0, 20.0], egui::TextEdit::singleline(&mut new.name));
        ui.label(muted(&net.crs_label));
        crate::edits::remove_button(app, ui, Item::Network(net.id));
    });
    if new != net && !new.name.trim().is_empty() {
        commit(app, new, u32::MAX);
    }
    if !net.import_report.is_empty() {
        egui::CollapsingHeader::new(format!(
            "Informe de importación ({})",
            net.import_report.len()
        ))
        .show(ui, |ui| {
            for r in &net.import_report {
                ui.label(r);
            }
        });
    }
    match net.validate_to_run() {
        Ok(()) => ui.colored_label(theme::OK, "Lista para simular."),
        Err(e) => ui.colored_label(theme::WARN, format!("Todavía no se puede simular: {e}")),
    };
    if net.nodes.is_empty() {
        ui.label(muted(
            "Dibujala en la Vista 2D con las herramientas de «Red».",
        ));
        return;
    }
    ui.separator();
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(430.0);
            element_list(app, ui, &net);
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("net_editor")
            .auto_shrink([false, false])
            .show(ui, |ui| ui.vertical(|ui| editor(app, ui)));
    });
}

fn group_tabs(ui: &mut egui::Ui, g: &mut Group, n: [usize; 3], last: &str) {
    ui.selectable_value(g, Group::Nodes, format!("Nodos ({})", n[0]));
    ui.selectable_value(g, Group::Links, format!("Enlaces ({})", n[1]));
    ui.selectable_value(g, Group::Inlets, format!("{last} ({})", n[2]));
}

/// Filas de ancho fijo con una elegible; sólo se dibujan las visibles.
/// Devuelve la fila en la que se hizo clic.
fn rows(
    ui: &mut egui::Ui,
    salt: &str,
    height: f32,
    widths: &[f32],
    head: &[&str],
    n: usize,
    row: impl Fn(usize) -> (Vec<(String, Option<Color32>)>, bool),
) -> Option<usize> {
    const H: f32 = 18.0;
    let total: f32 = widths.iter().sum();
    let cell = |p: &egui::Painter, rect: egui::Rect, k: usize, t: &str, c: Color32| {
        let x = rect.left() + widths[..k].iter().sum::<f32>();
        // El primer dato es el nombre; los demás, números a la derecha.
        let (pos, align) = if k == 0 {
            (x + 4.0, egui::Align2::LEFT_CENTER)
        } else {
            (x + widths[k] - 6.0, egui::Align2::RIGHT_CENTER)
        };
        p.with_clip_rect(egui::Rect::from_x_y_ranges(
            x..=x + widths[k],
            rect.y_range(),
        ))
        .text(
            egui::pos2(pos, rect.center().y),
            align,
            t,
            egui::FontId::proportional(12.5),
            c,
        );
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, H), egui::Sense::hover());
    for (k, t) in head.iter().enumerate() {
        cell(ui.painter(), rect, k, t, theme::MUTED);
    }
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt(salt)
        .max_height(height.max(120.0))
        .auto_shrink([true, false])
        .show_rows(ui, H, n, |ui, range| {
            for i in range {
                let (cells, on) = row(i);
                let (rect, r) = ui.allocate_exact_size(egui::vec2(total, H), egui::Sense::click());
                if on || r.hovered() {
                    let a = if on { 0.55 } else { 0.2 };
                    ui.painter()
                        .rect_filled(rect, 2.0, theme::ACCENT.linear_multiply(a));
                }
                let ink = if on {
                    Color32::WHITE
                } else {
                    ui.visuals().text_color()
                };
                for (k, (t, c)) in cells.iter().enumerate() {
                    cell(ui.painter(), rect, k, t, c.unwrap_or(ink));
                }
                if r.clicked() {
                    clicked = Some(i);
                }
            }
        });
    clicked
}

fn element_list(app: &mut AppState, ui: &mut egui::Ui, n: &Network) {
    ui.horizontal(|ui| {
        let counts = [n.nodes.len(), n.links.len(), n.inlets.len()];
        group_tabs(ui, &mut app.network.group, counts, "Sumideros");
        ui.add(
            egui::TextEdit::singleline(&mut app.network.filter)
                .hint_text("filtrar")
                .desired_width(90.0),
        );
    });
    let f = app.network.filter.to_lowercase();
    let keep = |name: &str| f.is_empty() || name.to_lowercase().contains(&f);
    let sel = app.network.selected;
    let height = ui.available_height();
    let name = |id: u32| n.node(id).map_or("?", |k| &k.name);
    let clicked = match app.network.group {
        Group::Nodes => {
            let v: Vec<_> = n.nodes.iter().filter(|k| keep(&k.name)).collect();
            rows(
                ui,
                "net_nodes",
                height,
                &[120.0, 90.0, 80.0, 80.0],
                &["Nombre", "Tipo", "Fondo [m]", "Tapa [m]"],
                v.len(),
                |i| {
                    let k = v[i];
                    let rim = k.rim().map_or("—".into(), |r| format!("{r:.2}"));
                    (
                        vec![
                            (k.name.clone(), None),
                            (node_label(k).into(), None),
                            (format!("{:.2}", k.invert), None),
                            (rim, None),
                        ],
                        sel == Some(k.id),
                    )
                },
            )
            .map(|i| v[i].id)
        }
        Group::Links => {
            let v: Vec<_> = n.links.iter().filter(|k| keep(&k.name)).collect();
            rows(
                ui,
                "net_links",
                height,
                &[100.0, 120.0, 100.0, 90.0],
                &["Nombre", "De, a", "Sección [m]", "Pendiente"],
                v.len(),
                |i| {
                    let k = v[i];
                    let size = match &k.kind {
                        LinkKind::Conduit(c) => match c.section {
                            Section::Circular { diameter } => format!("Ø {diameter:.2}"),
                            s => format!("{:.2}", s.height()),
                        },
                        o => o.label().into(),
                    };
                    let slope = n.slope(k);
                    // En contrapendiente funciona, pero suele ser un error.
                    let color = slope.filter(|s| *s < 0.0).map(|_| theme::WARN);
                    (
                        vec![
                            (k.name.clone(), None),
                            (format!("{}, {}", name(k.from), name(k.to)), None),
                            (size, None),
                            (
                                slope.map_or("—".into(), |s| format!("{:.2} %", 100.0 * s)),
                                color,
                            ),
                        ],
                        sel == Some(k.id),
                    )
                },
            )
            .map(|i| v[i].id)
        }
        Group::Inlets => {
            let v: Vec<_> = n.inlets.iter().filter(|k| keep(&k.name)).collect();
            rows(
                ui,
                "net_inlets",
                height,
                &[120.0, 110.0, 90.0, 80.0],
                &["Nombre", "Tipo", "Nodo", "Obstruido"],
                v.len(),
                |i| {
                    let k = v[i];
                    (
                        vec![
                            (k.name.clone(), None),
                            (k.kind.label().into(), None),
                            (name(k.node).into(), None),
                            (format!("{:.0} %", 100.0 * k.clogging), None),
                        ],
                        sel == Some(k.id),
                    )
                },
            )
            .map(|i| v[i].id)
        }
    };
    if let Some(id) = clicked {
        select(app, Some(id));
    }
}

fn node_label(n: &Node) -> &'static str {
    match n.kind {
        NodeKind::Chamber { .. } => "Cámara",
        NodeKind::Basin { .. } => "Reservorio",
        NodeKind::Outfall { .. } => "Descarga",
    }
}

/// En el panel de propiedades: el elemento elegido.
pub(crate) fn properties(app: &mut AppState, ui: &mut egui::Ui) {
    if app.network.selected.is_some() && current(app).is_some() {
        editor(app, ui);
        ui.separator();
    }
}

fn editor(app: &mut AppState, ui: &mut egui::Ui) {
    let (Some(id), Some(net)) = (app.network.selected, current(app).cloned()) else {
        ui.label(muted("Elegí un elemento."));
        return;
    };
    let mut new = net.clone();
    let mut remove = false;
    let terrain = |p: [f64; 2]| ground(app, p);
    let kind = if let Some(k) = net.node(id) {
        Some((node_label(k), k.name.clone()))
    } else if let Some(k) = net.links.iter().find(|k| k.id == id) {
        Some((k.kind.label(), k.name.clone()))
    } else {
        let k = net.inlets.iter().find(|k| k.id == id);
        k.map(|k| ("Sumidero", k.name.clone()))
    };
    let Some((label, name)) = kind else { return };
    let mut text = match &app.network.rename {
        Some((k, t)) if *k == id => t.clone(),
        _ => name.clone(),
    };
    ui.push_id(("net_element", id), |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).strong());
            ui.add(egui::TextEdit::singleline(&mut text).desired_width(120.0));
            remove = ui.button("Borrar").clicked();
        });
        if text != name {
            let mut trial = new.clone();
            set_name(&mut trial, id, text.trim());
            match trial.validate() {
                Ok(()) => new = trial,
                Err(e) => {
                    ui.colored_label(theme::ERROR, e.to_string());
                }
            }
        }
        if let Some(k) = new.nodes.iter_mut().find(|k| k.id == id) {
            node_editor(ui, k, terrain(k.position));
        } else if let Some(i) = new.links.iter().position(|k| k.id == id) {
            link_editor(ui, &mut new, i);
        } else if let Some(i) = new.inlets.iter().position(|k| k.id == id) {
            inlet_editor(ui, &mut new, i);
        }
    });
    app.network.rename = (text != name).then_some((id, text));
    if new != net {
        // El nombre también identifica al elemento en los resultados.
        commit(app, new, id);
    }
    if remove {
        delete_selected(app);
    }
}

fn set_name(n: &mut Network, id: u32, name: &str) {
    let names = n
        .nodes
        .iter_mut()
        .map(|k| (k.id, &mut k.name))
        .chain(n.links.iter_mut().map(|k| (k.id, &mut k.name)))
        .chain(n.inlets.iter_mut().map(|k| (k.id, &mut k.name)));
    for (k, v) in names {
        if k == id {
            *v = name.into();
        }
    }
}

fn grid(ui: &mut egui::Ui, salt: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(salt)
        .num_columns(2)
        .spacing([10.0, 5.0])
        .show(ui, body);
}

fn row(ui: &mut egui::Ui, label: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.label(label);
    ui.horizontal(body);
    ui.end_row();
}

/// Cota en metros: admite negativas.
fn level(ui: &mut egui::Ui, v: &mut f64) {
    ui.add(
        egui::DragValue::new(v)
            .speed(0.01)
            .max_decimals(3)
            .suffix(" m"),
    );
}

fn meters(ui: &mut egui::Ui, v: &mut f64) {
    unit_drag(ui, v, 1.0, " m", 1e5, 0.01);
}

fn optional_series(ui: &mut egui::Ui, s: &mut Option<TimeSeries>, label: &str) {
    let mut on = s.is_some();
    if ui.checkbox(&mut on, "Caudal externo").changed() {
        *s = on.then(|| TimeSeries::constant(0.01));
    }
    if let Some(s) = s {
        series_editor(ui, s, label, 0.0);
    }
}

fn node_editor(ui: &mut egui::Ui, n: &mut Node, terrain: Option<f64>) {
    let outfall = n.is_outfall();
    grid(ui, "node", |ui| {
        row(ui, "Cota de fondo", |ui| level(ui, &mut n.invert));
        if let NodeKind::Chamber { rim, .. } | NodeKind::Basin { rim, .. } = &mut n.kind {
            row(ui, "Cota de tapa", |ui| {
                level(ui, rim);
                if let Some(z) = terrain
                    && ui
                        .button("Terreno")
                        .on_hover_text(format!("Usar la cota del terreno: {z:.2} m"))
                        .clicked()
                {
                    *rim = (z * 1000.0).round() / 1000.0;
                }
            });
            row(ui, "Profundidad", |ui| {
                ui.label(format!("{:.2} m", *rim - n.invert));
            });
        }
        match &mut n.kind {
            NodeKind::Chamber { area, cover, .. } => {
                row(ui, "Área en planta", |ui| {
                    unit_drag(ui, area, 1.0, " m²", 1e6, 0.01);
                });
                row(ui, "Tapa", |ui| {
                    let d = match cover {
                        Cover::Sealed => 0.6,
                        Cover::Lid { diameter } | Cover::Open { diameter } => *diameter,
                    };
                    let items = [
                        (Cover::Lid { diameter: d }, "Apoyada: deja salir"),
                        (Cover::Open { diameter: d }, "Abierta: entra y sale"),
                        (Cover::Sealed, "Estanca"),
                    ]
                    .map(|(c, t)| (c, t.to_string()));
                    combo(ui, "cover", cover, &items);
                });
                if let Cover::Lid { diameter } | Cover::Open { diameter } = cover {
                    row(ui, "Diámetro de boca", |ui| meters(ui, diameter));
                }
            }
            NodeKind::Basin { .. } => {}
            NodeKind::Outfall { tailwater, flap } => {
                row(ui, "Nivel aguas abajo", |ui| {
                    let options = [
                        (Tailwater::Free, "Caída libre"),
                        (Tailwater::Normal, "Tirante normal"),
                        (Tailwater::Fixed(n.invert), "Cota fija"),
                        (
                            Tailwater::Series(TimeSeries::constant(n.invert)),
                            "Cota variable",
                        ),
                        (Tailwater::Surface, "Vuelca al terreno 2D"),
                    ];
                    let same = |a: &Tailwater, b: &Tailwater| {
                        std::mem::discriminant(a) == std::mem::discriminant(b)
                    };
                    let now = options.iter().find(|o| same(&o.0, tailwater));
                    egui::ComboBox::from_id_salt("tailwater")
                        .selected_text(now.map_or("", |o| o.1))
                        .show_ui(ui, |ui| {
                            for (t, name) in &options {
                                let on = same(t, tailwater);
                                if ui.selectable_label(on, *name).clicked() && !on {
                                    *tailwater = t.clone();
                                }
                            }
                        });
                });
                if let Tailwater::Fixed(h) = tailwater {
                    row(ui, "Cota del agua", |ui| level(ui, h));
                }
                if *tailwater == Tailwater::Surface {
                    row(ui, "", |ui| {
                        ui.label(muted("No admite que el agua vuelva a entrar."));
                    });
                } else {
                    row(ui, "Clapeta", |ui| {
                        ui.checkbox(flap, "impide el reflujo");
                    });
                }
            }
        }
        if !outfall {
            row(ui, "Tirante inicial", |ui| meters(ui, &mut n.initial_depth));
        }
        row(ui, "Posición", |ui| {
            for v in &mut n.position {
                ui.add(egui::DragValue::new(v).speed(0.1).max_decimals(2));
            }
        });
    });
    match &mut n.kind {
        NodeKind::Basin { curve, .. } => {
            pairs(ui, curve, ["Altura [m]", "Área [m²]"], |last| {
                (last.0 + 0.5, last.1)
            });
        }
        NodeKind::Outfall {
            tailwater: Tailwater::Series(s),
            ..
        } => series_editor(ui, s, "Cota [m]", f64::NEG_INFINITY),
        _ => {}
    }
    if !outfall {
        optional_series(ui, &mut n.inflow, "Caudal [m³/s]");
    }
}

/// Tabla editable de pares.
fn pairs(
    ui: &mut egui::Ui,
    v: &mut Vec<(f64, f64)>,
    head: [&str; 2],
    next: impl Fn((f64, f64)) -> (f64, f64),
) {
    let mut drop = None;
    egui::Grid::new("pairs").num_columns(3).show(ui, |ui| {
        ui.label(muted(head[0]));
        ui.label(muted(head[1]));
        ui.end_row();
        let n = v.len();
        for (k, p) in v.iter_mut().enumerate() {
            ui.add(egui::DragValue::new(&mut p.0).speed(0.01).max_decimals(3));
            ui.add(egui::DragValue::new(&mut p.1).speed(0.01).max_decimals(4));
            if n > 1 && ui.button("Quitar").clicked() {
                drop = Some(k);
            }
            ui.end_row();
        }
    });
    if let Some(k) = drop {
        v.remove(k);
    }
    if ui.button("+ Punto").clicked() {
        v.push(next(v.last().copied().unwrap_or((0.0, 1.0))));
    }
}

fn distance(n: &Network, l: &Link) -> Option<f64> {
    let (a, b) = (n.node(l.from)?.position, n.node(l.to)?.position);
    Some((a[0] - b[0]).hypot(a[1] - b[1]))
}

fn link_editor(ui: &mut egui::Ui, n: &mut Network, i: usize) {
    let slope = n.slope(&n.links[i]);
    let measured = distance(n, &n.links[i]);
    let name = |id: u32| n.node(id).map_or("?".to_string(), |k| k.name.clone());
    let ends = format!("de {} a {}", name(n.links[i].from), name(n.links[i].to));
    let l = &mut n.links[i];
    grid(ui, "link", |ui| {
        row(ui, "Sentido", |ui| {
            ui.label(ends);
            if ui.button("Invertir").clicked() {
                std::mem::swap(&mut l.from, &mut l.to);
                if let LinkKind::Conduit(c) = &mut l.kind {
                    c.offsets.reverse();
                }
            }
        });
        row(ui, "Tipo", |ui| {
            let options = [
                LinkKind::Conduit(Conduit {
                    length: measured.unwrap_or(50.0).max(1.0),
                    ..Default::default()
                }),
                LinkKind::Weir {
                    crest: 0.5,
                    height: 1.0,
                    width: 1.0,
                    coefficient: 1.84,
                    flap: false,
                },
                LinkKind::Orifice {
                    crest: 0.0,
                    bottom: false,
                    height: 0.3,
                    width: None,
                    coefficient: 0.65,
                    flap: false,
                },
                LinkKind::Pump {
                    curve: vec![(0.0, 0.05), (5.0, 0.0)],
                    start_depth: 1.0,
                    stop_depth: 0.3,
                },
            ];
            egui::ComboBox::from_id_salt("link_kind")
                .selected_text(l.kind.label())
                .show_ui(ui, |ui| {
                    for o in options {
                        let on = o.label() == l.kind.label();
                        if ui.selectable_label(on, o.label()).clicked() && !on {
                            l.kind = o;
                        }
                    }
                });
        });
        match &mut l.kind {
            LinkKind::Conduit(c) => conduit_rows(ui, c, slope, measured),
            LinkKind::Weir {
                crest,
                height,
                width,
                coefficient,
                flap,
            } => {
                row(ui, "Umbral sobre el fondo", |ui| meters(ui, crest));
                row(ui, "Altura libre", |ui| meters(ui, height));
                row(ui, "Ancho", |ui| meters(ui, width));
                row(ui, "Coeficiente", |ui| {
                    unit_drag(ui, coefficient, 1.0, " m½/s", 10.0, 0.01);
                });
                row(ui, "Clapeta", |ui| {
                    ui.checkbox(flap, "impide el reflujo");
                });
            }
            LinkKind::Orifice {
                crest,
                bottom,
                height,
                width,
                coefficient,
                flap,
            } => {
                row(ui, "Ubicación", |ui| {
                    ui.selectable_value(bottom, false, "En la pared");
                    ui.selectable_value(bottom, true, "En el piso");
                });
                row(ui, "Altura sobre el fondo", |ui| meters(ui, crest));
                let mut round = width.is_none();
                row(ui, "Forma", |ui| {
                    ui.selectable_value(&mut round, true, "Circular");
                    ui.selectable_value(&mut round, false, "Rectangular");
                });
                if round != width.is_none() {
                    *width = (!round).then_some(*height);
                }
                let what = if round { "Diámetro" } else { "Altura" };
                row(ui, what, |ui| meters(ui, height));
                if let Some(w) = width {
                    row(ui, "Ancho", |ui| meters(ui, w));
                }
                row(ui, "Coeficiente", |ui| {
                    unit_drag(ui, coefficient, 1.0, "", 1.0, 0.01);
                });
                row(ui, "Clapeta", |ui| {
                    ui.checkbox(flap, "impide el reflujo");
                });
            }
            LinkKind::Pump {
                start_depth,
                stop_depth,
                ..
            } => {
                row(ui, "Arranca con tirante", |ui| meters(ui, start_depth));
                row(ui, "Para con tirante", |ui| meters(ui, stop_depth));
            }
        }
    });
    if let LinkKind::Pump { curve, .. } = &mut l.kind {
        pairs(ui, curve, ["Altura [m]", "Caudal [m³/s]"], |last| {
            (last.0 + 1.0, 0.0)
        });
    }
}

fn conduit_rows(ui: &mut egui::Ui, c: &mut Conduit, slope: Option<f64>, measured: Option<f64>) {
    row(ui, "Longitud", |ui| {
        meters(ui, &mut c.length);
        if let Some(d) = measured
            && (d - c.length).abs() > 0.01
            && ui
                .button("Medir")
                .on_hover_text(format!("Distancia en planta: {d:.2} m"))
                .clicked()
        {
            c.length = (d * 100.0).round() / 100.0;
        }
    });
    if let Some(s) = slope {
        row(ui, "Pendiente", |ui| {
            let t = format!("{:.3} %", 100.0 * s);
            if s < 0.0 {
                ui.colored_label(theme::WARN, format!("{t} (contrapendiente)"));
            } else {
                ui.label(t);
            }
        });
    }
    row(ui, "Manning", |ui| {
        unit_drag(ui, &mut c.manning, 1.0, "", 1.0, 0.0005);
    });
    row(ui, "Sección", |ui| {
        let h = c.section.height();
        let options = [
            Section::Circular { diameter: h },
            Section::RectClosed {
                height: h,
                width: h,
            },
            Section::RectOpen {
                height: h,
                width: h,
            },
            Section::Trapezoidal {
                height: h,
                bottom: h,
                left: 1.0,
                right: 1.0,
            },
            Section::Egg { height: h },
        ];
        egui::ComboBox::from_id_salt("section")
            .selected_text(c.section.label())
            .show_ui(ui, |ui| {
                for o in options {
                    let on = o.label() == c.section.label();
                    if ui.selectable_label(on, o.label()).clicked() && !on {
                        c.section = o;
                        if !o.supports_blockage() {
                            c.blockage = 0.0;
                        }
                    }
                }
            });
    });
    match &mut c.section {
        Section::Circular { diameter } => row(ui, "Diámetro", |ui| meters(ui, diameter)),
        Section::RectClosed { height, width } | Section::RectOpen { height, width } => {
            row(ui, "Altura", |ui| meters(ui, height));
            row(ui, "Ancho", |ui| meters(ui, width));
        }
        Section::Trapezoidal {
            height,
            bottom,
            left,
            right,
        } => {
            row(ui, "Altura", |ui| meters(ui, height));
            row(ui, "Base", |ui| meters(ui, bottom));
            row(ui, "Taludes (H:V)", |ui| {
                unit_drag(ui, left, 1.0, "", 100.0, 0.05);
                unit_drag(ui, right, 1.0, "", 100.0, 0.05);
            });
        }
        Section::Egg { height } => row(ui, "Altura", |ui| meters(ui, height)),
    }
    row(ui, "Conductos en paralelo", |ui| {
        ui.add(egui::DragValue::new(&mut c.barrels).range(1..=50));
    });
    row(ui, "Fondo sobre el nodo", |ui| {
        for v in &mut c.offsets {
            meters(ui, v);
        }
    });
    row(ui, "Pérdidas K (entrada, salida)", |ui| {
        for v in &mut c.losses {
            unit_drag(ui, v, 1.0, "", 100.0, 0.05);
        }
    });
    row(ui, "Obstrucción", |ui| {
        if c.section.supports_blockage() {
            unit_drag(ui, &mut c.blockage, 0.01, " %", 95.0, 1.0);
        } else {
            ui.label(muted("no disponible en esta sección"));
        }
    });
    row(ui, "Falla", |ui| {
        let mut on = c.closed_from.is_some();
        if ui.checkbox(&mut on, "se cierra a los").changed() {
            c.closed_from = on.then_some(0.0);
        }
        if let Some(t) = &mut c.closed_from {
            unit_drag(ui, t, 60.0, " min", 1e5, 1.0);
        }
    });
    row(ui, "Clapeta", |ui| {
        ui.checkbox(&mut c.flap, "impide el reflujo");
    });
}

fn inlet_editor(ui: &mut egui::Ui, n: &mut Network, i: usize) {
    let nodes: Vec<_> = n
        .nodes
        .iter()
        .filter(|k| !k.is_outfall())
        .map(|k| (k.id, k.name.clone()))
        .collect();
    let s = &mut n.inlets[i];
    grid(ui, "inlet", |ui| {
        row(ui, "Desagua en", |ui| {
            combo(ui, "inlet_node", &mut s.node, &nodes)
        });
        row(ui, "Tipo", |ui| {
            for k in [DEFAULT_CURB, DEFAULT_GRATE] {
                let on = k.label() == s.kind.label();
                if ui.selectable_label(on, k.label()).clicked() && !on {
                    s.kind = k;
                }
            }
        });
        match &mut s.kind {
            InletKind::Curb { length, height } => {
                row(ui, "Longitud", |ui| meters(ui, length));
                row(ui, "Altura", |ui| meters(ui, height));
            }
            InletKind::Grate {
                length,
                width,
                open_fraction,
                curb,
            } => {
                row(ui, "Longitud", |ui| meters(ui, length));
                row(ui, "Ancho", |ui| meters(ui, width));
                row(ui, "Área libre", |ui| {
                    unit_drag(ui, open_fraction, 0.01, " %", 100.0, 1.0);
                });
                row(ui, "Cordón", |ui| {
                    ui.checkbox(curb, "entra por tres lados");
                });
            }
        }
        row(ui, "Obstruido", |ui| {
            unit_drag(ui, &mut s.clogging, 0.01, " %", 100.0, 1.0);
        });
        row(ui, "Posición", |ui| {
            for v in &mut s.position {
                ui.add(egui::DragValue::new(v).speed(0.1).max_decimals(2));
            }
        });
    });
    ui.label(muted("Captación según FHWA HEC-22 (vertedero y orificio)."));
}

const DEFAULT_CURB: InletKind = InletKind::Curb {
    length: 1.5,
    height: 0.15,
};
const DEFAULT_GRATE: InletKind = InletKind::Grate {
    length: 1.0,
    width: 0.5,
    open_fraction: 0.5,
    curb: true,
};

// ---------------------------------------------------------------- vista 2D

pub(crate) fn toolbar(app: &mut AppState, ui: &mut egui::Ui) {
    if current(app).is_none() || app.network.hidden {
        return;
    }
    let mut undo = None;
    ui.horizontal(|ui| {
        let u = &mut app.network;
        let before = u.tool;
        ui.label(muted("Red"));
        for (t, name) in [
            (Tool::Select, "Editar"),
            (Tool::Chamber, "Cámara"),
            (Tool::Basin, "Reservorio"),
            (Tool::Outfall, "Descarga"),
            (Tool::Inlet, "Sumidero"),
            (Tool::Link, "Conducto"),
        ] {
            ui.selectable_value(&mut u.tool, t, name);
        }
        if u.tool != before {
            (u.link_from, u.drag) = (None, None);
        }
        for (back, name, n) in [
            (true, "Deshacer", u.undo.len()),
            (false, "Rehacer", u.redo.len()),
        ] {
            if ui.add_enabled(n > 0, egui::Button::new(name)).clicked() {
                undo = Some(back);
            }
        }
        ui.separator();
        ui.label(
            muted(match u.tool {
                Tool::Off => "",
                Tool::Select => "Clic: elegir · arrastrar: mover · Supr: borrar · Esc: salir",
                Tool::Inlet => "Clic: ubicar; desagua en la cámara más cercana · Esc: terminar",
                Tool::Link => "Clic en cada nodo, de aguas arriba a aguas abajo · Esc: terminar",
                _ => "Clic: ubicar; la tapa toma la cota del terreno · Esc: terminar",
            })
            .small(),
        );
    });
    if let Some(back) = undo {
        undo_redo(app, back);
    }
}

fn segment_distance(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let d = b - a;
    let t = ((p - a).dot(d) / d.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + d * t).distance(p)
}

/// Nodo bajo el cursor.
fn node_at(n: &Network, xf: &MapXform, p: egui::Pos2) -> Option<u32> {
    n.nodes
        .iter()
        .map(|k| (xf.to_screen(k.position).distance(p), k.id))
        .filter(|q| q.0 <= PICK_PX)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|q| q.1)
}

fn element_at(n: &Network, xf: &MapXform, p: egui::Pos2) -> Option<u32> {
    let near = |q: &(f32, u32)| q.0 <= PICK_PX;
    let least = |a: &(f32, u32), b: &(f32, u32)| a.0.total_cmp(&b.0);
    node_at(n, xf, p)
        .or_else(|| {
            n.inlets
                .iter()
                .map(|k| (xf.to_screen(k.position).distance(p), k.id))
                .filter(near)
                .min_by(least)
                .map(|q| q.1)
        })
        .or_else(|| {
            n.links
                .iter()
                .filter_map(|l| {
                    let (a, b) = (n.node(l.from)?.position, n.node(l.to)?.position);
                    let d = segment_distance(p, xf.to_screen(a), xf.to_screen(b));
                    Some((d, l.id))
                })
                .filter(near)
                .min_by(least)
                .map(|q| q.1)
        })
}

/// Mueve un nodo o sumidero. Los conductos cuya longitud era la distancia en
/// planta la siguen; una longitud cargada a mano no se toca.
fn move_element(n: &mut Network, id: u32, to: [f64; 2]) {
    if let Some(i) = n.inlets.iter_mut().find(|i| i.id == id) {
        i.position = to;
        return;
    }
    let follows: Vec<bool> = n
        .links
        .iter()
        .map(|l| match (&l.kind, distance(n, l)) {
            (LinkKind::Conduit(c), Some(d)) => {
                (l.from == id || l.to == id) && (c.length - d).abs() < 0.01
            }
            _ => false,
        })
        .collect();
    if let Some(k) = n.nodes.iter_mut().find(|k| k.id == id) {
        k.position = to;
    }
    for i in (0..n.links.len()).filter(|i| follows[*i]) {
        let d = distance(n, &n.links[i]).unwrap_or(1.0);
        if let LinkKind::Conduit(c) = &mut n.links[i].kind {
            c.length = ((d * 100.0).round() / 100.0).max(0.01);
        }
    }
}

/// Elemento nuevo en `p`; `z`, cota del terreno.
fn place(n: &mut Network, tool: Tool, p: [f64; 2], z: Option<f64>) -> Result<u32, String> {
    let z = (z.unwrap_or(0.0) * 1000.0).round() / 1000.0;
    if tool == Tool::Inlet {
        let near = n
            .nodes
            .iter()
            .filter(|k| !k.is_outfall())
            .map(|k| ((k.position[0] - p[0]).hypot(k.position[1] - p[1]), k.id))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, node)) = near else {
            return Err("Primero ubicá la cámara en la que desagua el sumidero.".into());
        };
        let (name, id) = (n.free_name("S"), n.new_id());
        n.inlets.push(Inlet {
            id,
            name,
            position: p,
            node,
            kind: DEFAULT_CURB,
            clogging: 0.0,
        });
        return Ok(id);
    }
    let (prefix, invert, kind) = match tool {
        Tool::Basin => (
            "R",
            z - 2.0,
            NodeKind::Basin {
                rim: z,
                curve: vec![(0.0, 50.0), (2.0, 100.0)],
            },
        ),
        Tool::Outfall => (
            "D",
            z - 1.5,
            NodeKind::Outfall {
                tailwater: Tailwater::Free,
                flap: false,
            },
        ),
        _ => (
            "C",
            z - 1.5,
            NodeKind::Chamber {
                rim: z,
                area: inp::DEFAULT_CHAMBER_AREA,
                cover: Cover::Lid { diameter: 0.6 },
            },
        ),
    };
    let (name, id) = (n.free_name(prefix), n.new_id());
    n.nodes.push(Node {
        id,
        name,
        position: p,
        invert,
        initial_depth: 0.0,
        inflow: None,
        kind,
    });
    Ok(id)
}

fn connect(n: &mut Network, a: u32, b: u32) -> Result<u32, String> {
    let (Some(from), Some(to)) = (n.node(a), n.node(b)) else {
        return Err("El nodo ya no existe.".into());
    };
    let (from, to) = match (from.is_outfall(), to.is_outfall()) {
        (true, true) => return Err("No se puede unir una descarga con otra.".into()),
        (true, false) => (to, from),
        _ => (from, to),
    };
    if to.is_outfall() && n.links.iter().any(|l| l.to == to.id || l.from == to.id) {
        return Err(format!("La descarga '{}' ya tiene un enlace.", to.name));
    }
    let length = (from.position[0] - to.position[0]).hypot(from.position[1] - to.position[1]);
    let (from, to) = (from.id, to.id);
    let (name, id) = (n.free_name("T"), n.new_id());
    n.links.push(Link {
        id,
        name,
        from,
        to,
        kind: LinkKind::Conduit(Conduit {
            length: ((length * 100.0).round() / 100.0).max(0.01),
            ..Default::default()
        }),
    });
    Ok(id)
}

/// Devuelve `true` si consumió el arrastre con el botón principal.
pub(crate) fn interact(
    app: &mut AppState,
    ui: &egui::Ui,
    resp: &egui::Response,
    xf: &MapXform,
) -> bool {
    let typing = ui.ctx().text_edit_focused();
    let (esc, del) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Escape),
            i.key_pressed(egui::Key::Delete),
        )
    });
    if esc && !typing {
        let u = &mut app.network;
        if u.link_from.take().is_none() {
            u.tool = if u.tool == Tool::Select {
                Tool::Off
            } else {
                Tool::Select
            };
        }
        u.drag = None;
    }
    if del && !typing {
        delete_selected(app);
    }
    let Some(net) = current(app).cloned() else {
        return false;
    };
    let clicked = resp
        .clicked()
        .then(|| resp.interact_pointer_pos())
        .flatten();
    match app.network.tool {
        Tool::Off => {}
        Tool::Select => {
            if resp.drag_started_by(egui::PointerButton::Primary)
                // El arrastre empieza donde se apretó, no donde se detectó.
                && let Some(p) = ui.input(|i| i.pointer.press_origin())
                && let Some(id) = element_at(&net, xf, p)
                && !net.links.iter().any(|l| l.id == id)
            {
                select(app, Some(id));
                app.network.drag = Some((id, xf.to_world(p)));
            }
            if let Some(d) = app.network.drag.as_mut() {
                if let Some(p) = resp.interact_pointer_pos() {
                    d.1 = xf.to_world(p);
                }
                if resp.drag_stopped() {
                    let (id, to) = app.network.drag.take().expect("hay arrastre");
                    let mut n = net;
                    move_element(&mut n, id, to);
                    commit(app, n, 0);
                }
                return true;
            }
            if let Some(p) = clicked {
                select(app, element_at(&net, xf, p));
            }
        }
        Tool::Link => {
            if let Some(p) = clicked {
                let hit = node_at(&net, xf, p);
                match (app.network.link_from, hit) {
                    (None, Some(id)) => app.network.link_from = Some(id),
                    (Some(a), Some(b)) if a != b => {
                        let mut n = net;
                        match connect(&mut n, a, b) {
                            Ok(id) => {
                                let ends = n.node(b).is_some_and(Node::is_outfall);
                                commit(app, n, 0);
                                select(app, Some(id));
                                app.network.link_from = (!ends).then_some(b);
                            }
                            Err(e) => app.push_log(Level::Warn, e),
                        }
                    }
                    _ => {}
                }
            }
        }
        tool => {
            if let Some(p) = clicked {
                let at = xf.to_world(p);
                let z = ground(app, at);
                if z.is_none() && tool != Tool::Inlet {
                    app.push_log(
                        Level::Warn,
                        "Sin terreno en ese punto: revisá las cotas del elemento.",
                    );
                }
                let mut n = net;
                match place(&mut n, tool, at, z) {
                    Ok(id) => {
                        commit(app, n, 0);
                        select(app, Some(id));
                    }
                    Err(e) => app.push_log(Level::Warn, e),
                }
            }
        }
    }
    false
}

/// Colores de la corrida mostrada, si es de la red que se dibuja. Con una sola
/// red en el proyecto es esa, aunque se le haya cambiado el nombre.
fn run_colors(app: &AppState) -> Option<&NetworkSummary> {
    if app.network.plain_colors {
        return None;
    }
    let s = crate::surface_ui::shown_run(app)?
        .summary
        .network
        .as_ref()?;
    let only = app.open.as_ref()?.project.networks.len() == 1;
    (only || current(app)?.name == s.name).then_some(s)
}

pub(crate) fn fill_color(f: f64) -> Color32 {
    if f >= FULL[1] {
        theme::ERROR
    } else if f >= FULL[0] {
        theme::WARN
    } else {
        theme::OK
    }
}

pub(crate) fn paint(
    app: &AppState,
    painter: &egui::Painter,
    xf: &MapXform,
    hover: Option<egui::Pos2>,
) {
    let u = &app.network;
    if u.hidden {
        return;
    }
    let Some(net) = current(app) else { return };
    let moved;
    let net = match u.drag {
        Some((id, to)) => {
            let mut n = net.clone();
            move_element(&mut n, id, to);
            moved = n;
            &moved
        }
        None => net,
    };
    let run = run_colors(app);
    let fills: HashMap<&str, f64> = run
        .iter()
        .flat_map(|r| &r.links)
        .filter_map(|k| Some((k.name.as_str(), k.max_fill?)))
        .collect();
    let peaks: HashMap<&str, bool> = run
        .iter()
        .flat_map(|r| &r.nodes)
        .map(|k| (k.name.as_str(), k.max_level > k.rim))
        .collect();
    let clip = painter.clip_rect().expand(20.0);
    let names = xf.scale <= NAMES_SCALE;
    let font = egui::FontId::proportional(11.0);
    let write = |at: egui::Pos2, t: &str| {
        let g = painter.layout_no_wrap(t.into(), font.clone(), Color32::from_gray(240));
        let r = egui::Rect::from_min_size(at, g.size());
        painter.rect_filled(r.expand(1.5), 2.0, Color32::from_black_alpha(150));
        painter.galley(at, g, Color32::WHITE);
    };
    let position: HashMap<u32, egui::Pos2> = net
        .nodes
        .iter()
        .map(|k| (k.id, xf.to_screen(k.position)))
        .collect();
    for i in &net.inlets {
        let p = xf.to_screen(i.position);
        let Some(q) = position.get(&i.node) else {
            continue;
        };
        if clip.contains(p) || clip.contains(*q) {
            painter.add(egui::Shape::dashed_line(
                &[p, *q],
                Stroke::new(1.0, INLET.linear_multiply(0.7)),
                4.0,
                3.0,
            ));
        }
    }
    for l in &net.links {
        let (Some(a), Some(b)) = (position.get(&l.from), position.get(&l.to)) else {
            continue;
        };
        if !clip.intersects(egui::Rect::from_two_pos(*a, *b)) {
            continue;
        }
        let on = u.selected == Some(l.id);
        let color = fills.get(l.name.as_str()).map_or(LINK, |f| fill_color(*f));
        if on {
            painter.line_segment([*a, *b], Stroke::new(7.0, Color32::from_white_alpha(90)));
        }
        painter.line_segment([*a, *b], Stroke::new(3.0, color));
        // Flecha en el medio, en el sentido del enlace.
        let d = *b - *a;
        if d.length() > 30.0 {
            let (t, m) = (d.normalized(), *a + d * 0.5);
            let s = Vec2::new(-t.y, t.x);
            painter.add(egui::Shape::convex_polygon(
                vec![m + t * 7.0, m - t * 5.0 + s * 5.0, m - t * 5.0 - s * 5.0],
                color,
                Stroke::NONE,
            ));
            if names && d.length() > 70.0 {
                write(m + Vec2::new(8.0, 6.0), &l.name);
            }
        }
    }
    for i in &net.inlets {
        let p = xf.to_screen(i.position);
        if !clip.contains(p) {
            continue;
        }
        let r = egui::Rect::from_center_size(p, Vec2::splat(8.0));
        painter.rect_filled(r, 0.0, INLET);
        let on = u.selected == Some(i.id);
        let edge = if on { Color32::WHITE } else { Color32::BLACK };
        let w = if on { 2.0 } else { 1.0 };
        painter.rect_stroke(r, 0.0, Stroke::new(w, edge), egui::StrokeKind::Outside);
        if names {
            write(p + Vec2::new(7.0, -6.0), &i.name);
        }
    }
    for k in &net.nodes {
        let p = position[&k.id];
        if !clip.contains(p) {
            continue;
        }
        let color = match peaks.get(k.name.as_str()) {
            Some(true) => theme::ERROR,
            Some(false) => theme::OK,
            None => NODE,
        };
        let on = u.selected == Some(k.id) || u.link_from == Some(k.id);
        let edge = if on {
            Stroke::new(2.5, Color32::WHITE)
        } else {
            Stroke::new(1.0, Color32::BLACK)
        };
        match k.kind {
            NodeKind::Chamber { .. } => {
                painter.circle(p, 5.5, color, edge);
            }
            NodeKind::Basin { .. } => {
                let r = egui::Rect::from_center_size(p, Vec2::splat(13.0));
                painter.rect(r, 1.0, color, edge, egui::StrokeKind::Outside);
            }
            NodeKind::Outfall { .. } => {
                let v = [[-7.0, -6.0], [7.0, -6.0], [0.0, 7.0]];
                painter.add(egui::Shape::convex_polygon(
                    v.map(|q| p + Vec2::from(q)).to_vec(),
                    NODE,
                    edge,
                ));
            }
        }
        if names {
            write(p + Vec2::new(8.0, -16.0), &k.name);
        }
    }
    if let (Some(a), Some(h)) = (u.link_from.and_then(|id| position.get(&id)), hover) {
        painter.line_segment([*a, h], Stroke::new(1.5, LINK));
    }
}

/// Qué significan los colores de la red, si muestran una corrida.
pub(crate) fn paint_legend(app: &AppState, painter: &egui::Painter, view: egui::Rect) {
    if app.network.hidden || current(app).is_none() || run_colors(app).is_none() {
        return;
    }
    legend(painter, view, "Red: máximos de la corrida");
}

pub(crate) fn legend(painter: &egui::Painter, view: egui::Rect, title: &str) {
    let font = egui::FontId::proportional(12.0);
    let ink = Color32::from_gray(235);
    let at = view.left_top() + egui::vec2(12.0, 10.0);
    let frame = egui::Rect::from_min_size(at, egui::vec2(222.0, 78.0));
    painter.rect_filled(frame, 2.0, Color32::from_black_alpha(190));
    let line = |k: usize, t: &str, x: f32| {
        painter.text(
            at + egui::vec2(x, 6.0 + 17.0 * k as f32),
            egui::Align2::LEFT_TOP,
            t,
            font.clone(),
            ink,
        );
    };
    line(0, title, 8.0);
    for (k, c, t) in [
        (1, theme::OK, "Conducto con capacidad libre"),
        (2, theme::WARN, "Más del 80 % lleno"),
        (3, theme::ERROR, "En carga, o cámara que rebalsa"),
    ] {
        let y = at.y + 14.0 + 17.0 * k as f32;
        painter.line_segment(
            [egui::pos2(at.x + 8.0, y), egui::pos2(at.x + 26.0, y)],
            Stroke::new(3.0, c),
        );
        line(k, t, 34.0);
    }
}

// -------------------------------------------------------------- resultados

/// `height`: alto visible del panel.
pub(crate) fn results(
    app: &mut NetworkUi,
    ui: &mut egui::Ui,
    run: &Run,
    s: &NetworkSummary,
    height: f32,
) {
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| balance(ui, s));
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                let n = [s.nodes.len(), s.links.len(), s.openings.len()];
                group_tabs(ui, &mut app.result_group, n, "Bocas");
                let mut on = !app.plain_colors;
                if ui.checkbox(&mut on, "Colorear la Vista 2D").changed() {
                    app.plain_colors = !on;
                }
            });
            if let Some(n) = result_list(app, ui, s, height - 60.0) {
                app.result_name = n;
            }
        });
        ui.add_space(12.0);
        ui.vertical(|ui| curve(app, ui, run));
    });
}

fn balance(ui: &mut egui::Ui, s: &NetworkSummary) {
    let b = &s.balance;
    ui.label(RichText::new("Superficie y red juntas").strong());
    egui::Grid::new("joint")
        .num_columns(2)
        .spacing([14.0, 3.0])
        .show(ui, |ui| {
            // Sin "-0.00".
            let m3 = |v: f64| format!("{:.2} m³", (v * 100.0).round() / 100.0 + 0.0);
            for (k, v) in [
                (
                    "Error de volumen",
                    format!("{:.3} %", 100.0 * b.relative_error),
                ),
                ("Lluvia", m3(b.rain)),
                ("Entrada por bordes", m3(b.surface_inflow)),
                ("Entrada directa a la red", m3(b.network_inflow)),
                ("Infiltración", m3(b.infiltration)),
                ("Salida por bordes", m3(b.surface_outflow)),
                ("Salida por descargas", m3(b.network_outflow)),
                ("Desborde perdido", m3(b.flooded)),
                (
                    "Queda (superficie, red)",
                    format!(
                        "{:.2} + {:.2} m³",
                        b.surface_storage,
                        b.network_storage + b.transit
                    ),
                ),
                ("Captado por la red", m3(b.captured)),
                ("Devuelto por bocas", m3(b.surcharged)),
                ("Devuelto por descargas", m3(b.discharged)),
                ("Paso de la red", format!("{:.2} s", s.step_s)),
                (
                    "Continuidad de SWMM",
                    format!("{:.3} %", s.swmm_continuity_pct),
                ),
            ] {
                ui.label(muted(k));
                ui.label(v);
                ui.end_row();
            }
        });
}

/// Devuelve el nombre del elemento en el que se hizo clic.
fn result_list(
    u: &NetworkUi,
    ui: &mut egui::Ui,
    s: &NetworkSummary,
    height: f32,
) -> Option<String> {
    let on = |n: &str| u.result_name == n;
    match u.result_group {
        Group::Nodes => rows(
            ui,
            "res_nodes",
            height,
            &[120.0, 110.0, 110.0, 90.0],
            &[
                "Nombre",
                "Nivel máx. [m]",
                "Bajo la tapa [m]",
                "Perdido [m³]",
            ],
            s.nodes.len(),
            |i| {
                let k = &s.nodes[i];
                let free = k.rim - k.max_level;
                (
                    vec![
                        (k.name.clone(), None),
                        (format!("{:.3}", k.max_level), None),
                        (format!("{free:.3}"), (free < 0.0).then_some(theme::ERROR)),
                        (format!("{:.2}", k.flooded), None),
                    ],
                    on(&k.name),
                )
            },
        )
        .map(|i| s.nodes[i].name.clone()),
        Group::Links => rows(
            ui,
            "res_links",
            height,
            &[150.0, 140.0, 110.0],
            &["Nombre", "Caudal máx. [m³/s]", "Llenado máx."],
            s.links.len(),
            |i| {
                let k = &s.links[i];
                let color = k.max_fill.filter(|f| *f >= FULL[0]).map(fill_color);
                (
                    vec![
                        (k.name.clone(), None),
                        (format!("{:.4}", k.max_flow), None),
                        (
                            k.max_fill
                                .map_or("—".into(), |f| format!("{:.0} %", 100.0 * f)),
                            color,
                        ),
                    ],
                    on(&k.name),
                )
            },
        )
        .map(|i| s.links[i].name.clone()),
        Group::Inlets => rows(
            ui,
            "res_openings",
            height,
            &[110.0, 80.0, 80.0, 80.0, 80.0],
            &[
                "Boca",
                "Entra máx.",
                "Sale máx.",
                "Captado m³",
                "Devuelto m³",
            ],
            s.openings.len(),
            |i| {
                let k = &s.openings[i];
                let v = |x: f64, d: usize| (format!("{x:.d$}"), None);
                (
                    vec![
                        (k.name.clone(), None),
                        v(k.max_in, 3),
                        v(k.max_out, 3),
                        v(k.captured, 2),
                        (
                            format!("{:.2}", k.returned),
                            (k.returned > 0.005).then_some(theme::WARN),
                        ),
                    ],
                    on(&k.name),
                )
            },
        )
        .map(|i| s.openings[i].name.clone()),
    }
}

fn curve(u: &mut NetworkUi, ui: &mut egui::Ui, run: &Run) {
    let (file, what, unit) = match u.result_group {
        Group::Nodes => (LEVELS_FILE, "Nivel [m]", "m"),
        Group::Links => (FLOWS_FILE, "Caudal [m³/s]", "m³/s"),
        Group::Inlets => (EXCHANGE_FILE, "Caudal hacia la red [m³/s]", "m³/s"),
    };
    if u.table
        .as_ref()
        .is_none_or(|t| t.0 != run.dir || t.1 != file)
    {
        // Ilegible = tabla vacía: abajo se avisa.
        let t = run.table(file).unwrap_or_default();
        u.table = Some((run.dir.clone(), file, t));
    }
    let Some((_, _, (head, cols))) = &u.table else {
        return;
    };
    if cols.is_empty() {
        ui.colored_label(theme::ERROR, format!("No se pudo leer {file}."));
        return;
    }
    match head.iter().position(|h| *h == u.result_name) {
        Some(k) if k > 0 => {
            ui.label(RichText::new(&u.result_name).strong());
            let levels = u.result_group == Group::Nodes;
            line_plot(ui, what, unit, &cols[0], &cols[k], !levels);
        }
        _ => {
            ui.label(muted("Elegí un elemento para ver su curva."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_builds_a_network_that_runs() {
        let mut n = Network::new("R", String::new(), String::new());
        assert!(place(&mut n, Tool::Inlet, [0.0, 0.0], None).is_err());
        let a = place(&mut n, Tool::Chamber, [0.0, 0.0], Some(10.0)).unwrap();
        let b = place(&mut n, Tool::Chamber, [30.0, 40.0], Some(9.5)).unwrap();
        let o = place(&mut n, Tool::Outfall, [60.0, 40.0], Some(9.0)).unwrap();
        let i = place(&mut n, Tool::Inlet, [29.0, 38.0], Some(9.5)).unwrap();
        assert_eq!(n.inlets[0].node, b);
        let t = connect(&mut n, a, b).unwrap();
        // Desde la descarga: el sentido se acomoda.
        connect(&mut n, o, b).unwrap();
        assert_eq!((n.links[1].from, n.links[1].to), (b, o));
        assert!(connect(&mut n, a, o).is_err());
        n.validate_to_run().unwrap();

        let length = |n: &Network| match &n.links[0].kind {
            LinkKind::Conduit(c) => c.length,
            _ => unreachable!(),
        };
        assert_eq!((n.links[0].id, length(&n)), (t, 50.0));
        move_element(&mut n, a, [0.0, 40.0]);
        assert_eq!(length(&n), 30.0);
        if let LinkKind::Conduit(c) = &mut n.links[0].kind {
            c.length = 33.0;
        }
        move_element(&mut n, a, [0.0, 0.0]);
        assert_eq!(length(&n), 33.0);
        move_element(&mut n, i, [1.0, 1.0]);
        assert_eq!(n.inlets[0].position, [1.0, 1.0]);
    }
}
