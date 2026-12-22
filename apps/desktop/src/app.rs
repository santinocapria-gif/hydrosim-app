//! Estado y layout principal de la aplicación.

use crate::theme;
use crate::worker::{self, Worker, WorkerMessage};
use eframe::egui::{self, RichText};
use egui_dock::{DockArea, DockState, NodeIndex, Style, TabViewer};
use hs_model::Project;
use hs_project::{PACKAGE_EXT, ProjectStore};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Intervalo de autoguardado cuando hay cambios sin guardar.
const AUTOSAVE_EVERY: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    ProjectTree,
    Layers,
    View2D,
    View3D,
    Hydrology,
    Network,
    Surface,
    Properties,
    Simulation,
    Results,
    Timeline,
    Activity,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::ProjectTree => "Proyecto",
            Tab::Layers => "Capas",
            Tab::View2D => "Vista 2D",
            Tab::View3D => "Vista 3D",
            Tab::Hydrology => "Hidrología",
            Tab::Network => "Red de drenaje",
            Tab::Surface => "Superficie 2D",
            Tab::Properties => "Propiedades",
            Tab::Simulation => "Simulación",
            Tab::Results => "Resultados",
            Tab::Timeline => "Línea de tiempo",
            Tab::Activity => "Registro",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    Info,
    Warn,
    Error,
}

struct LogLine {
    time: String,
    level: Level,
    text: String,
}

pub(crate) struct OpenProject {
    pub(crate) store: ProjectStore,
    pub(crate) project: Project,
    pub(crate) dirty: bool,
    last_autosave: Instant,
}

/// Diálogos modales simples.
enum Modal {
    None,
    NewProject { name: String },
    Recovery,
    ConfirmDiscard { then: AfterDiscard },
    Remove(crate::edits::Item),
}

#[derive(Clone, Copy)]
enum AfterDiscard {
    New,
    Open,
    Close,
    Exit,
}

#[derive(Default)]
struct SwmmRun {
    rx: Option<Worker>,
    inp: Option<PathBuf>,
    started: Option<(i32, usize, usize)>,
    progress_s: f64,
    result: Option<WorkerMessage>,
}

pub struct HydrosimApp {
    dock: DockState<Tab>,
    state: AppState,
}

/// Estado de la aplicación excepto la distribución de paneles (que `DockArea`
/// toma prestada mientras dibuja).
pub(crate) struct AppState {
    reset_layout: bool,
    pub(crate) open: Option<OpenProject>,
    pub(crate) terrain: crate::terrain_ui::TerrainUi,
    pub(crate) vector: crate::vector_ui::VectorUi,
    pub(crate) hydro: crate::hydro_ui::HydroUi,
    pub(crate) network: crate::network_ui::NetworkUi,
    pub(crate) surface: crate::surface_ui::SurfaceUi,
    pub(crate) playback: crate::playback::Playback,
    pub(crate) view3d: crate::view3d::View3d,
    pub(crate) post: crate::post_ui::PostUi,
    pub(crate) gpu: crate::gpu_ui::GpuUi,
    pub(crate) edits: crate::edits::Edits,
    modal: Modal,
    log: Vec<LogLine>,
    swmm: SwmmRun,
    allow_exit: bool,
}

impl HydrosimApp {
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        let mut state = AppState::new();
        state.gpu = crate::gpu_ui::GpuUi::load(cc.storage);
        if let Some(p) = open {
            state.open_path(p);
        }
        Self {
            dock: default_layout(),
            state,
        }
    }
}

impl AppState {
    fn new() -> Self {
        Self {
            reset_layout: false,
            open: None,
            terrain: crate::terrain_ui::TerrainUi::default(),
            vector: crate::vector_ui::VectorUi::default(),
            hydro: crate::hydro_ui::HydroUi::default(),
            network: crate::network_ui::NetworkUi::default(),
            surface: crate::surface_ui::SurfaceUi::default(),
            playback: Default::default(),
            view3d: Default::default(),
            post: Default::default(),
            gpu: Default::default(),
            edits: Default::default(),
            modal: Modal::None,
            log: Vec::new(),
            swmm: SwmmRun::default(),
            allow_exit: false,
        }
    }

    pub(crate) fn push_log(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        match level {
            Level::Info => tracing::info!("{text}"),
            Level::Warn => tracing::warn!("{text}"),
            Level::Error => tracing::error!("{text}"),
        }
        let time = chrono::Local::now().format("%H:%M:%S").to_string();
        self.log.push(LogLine { time, level, text });
        if self.log.len() > 2000 {
            self.log.drain(0..500);
        }
    }

    /// Pide confirmación para quitar algo del proyecto.
    pub(crate) fn ask_removal(&mut self, item: crate::edits::Item) {
        self.modal = Modal::Remove(item);
    }

    fn is_dirty(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.dirty)
    }

    // ---------- acciones de proyecto ----------

    fn request(&mut self, action: AfterDiscard) {
        if self.is_dirty() || crate::surface_ui::running(self) {
            self.modal = Modal::ConfirmDiscard { then: action };
        } else {
            self.perform(action);
        }
    }

    fn perform(&mut self, action: AfterDiscard) {
        match action {
            AfterDiscard::New => {
                self.modal = Modal::NewProject {
                    name: "Proyecto nuevo".into(),
                }
            }
            AfterDiscard::Open => self.open_dialog(),
            AfterDiscard::Close => self.close_project(),
            AfterDiscard::Exit => {
                self.close_project();
                self.allow_exit = true;
            }
        }
    }

    fn create_project(&mut self, name: String) {
        let Some(parent) = rfd::FileDialog::new()
            .set_title("Carpeta donde crear el proyecto")
            .pick_folder()
        else {
            return;
        };
        let path = parent.join(folder_name(&name));
        let project = Project::new(name);
        match ProjectStore::create(&path, &project) {
            Ok(store) => {
                self.close_project();
                self.adopt(store, project);
                self.push_log(
                    Level::Info,
                    format!("Proyecto creado en {}", path.display()),
                );
            }
            Err(e) => self.push_log(Level::Error, format!("No se pudo crear el proyecto: {e}")),
        }
    }

    fn open_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Abrir proyecto HYDROSIM (carpeta .hsim)")
            .pick_folder()
        else {
            return;
        };
        self.open_path(path);
    }

    fn open_path(&mut self, path: PathBuf) {
        self.close_project();
        match ProjectStore::open(&path) {
            Ok(o) => {
                if o.unclean_shutdown {
                    self.push_log(Level::Warn, "La sesión anterior no se cerró correctamente.");
                }
                let recovery = o.recovery_available;
                self.adopt(o.store, o.project);
                self.push_log(Level::Info, format!("Proyecto abierto: {}", path.display()));
                if recovery {
                    self.modal = Modal::Recovery;
                }
            }
            Err(e) => self.push_log(
                Level::Error,
                format!("No se pudo abrir {}: {e}", path.display()),
            ),
        }
    }

    fn adopt(&mut self, store: ProjectStore, project: Project) {
        self.terrain = crate::terrain_ui::TerrainUi::default();
        self.terrain.active = project.terrains.first().map(|t| t.id);
        self.vector = crate::vector_ui::VectorUi::default();
        self.hydro = crate::hydro_ui::HydroUi::default();
        self.network = crate::network_ui::NetworkUi::default();
        self.surface = crate::surface_ui::SurfaceUi::default();
        self.playback = Default::default();
        self.view3d.reset();
        self.post = Default::default();
        self.edits = Default::default();
        self.vector.active = project.vectors.first().map(|v| v.id);
        self.open = Some(OpenProject {
            store,
            project,
            dirty: false,
            last_autosave: Instant::now(),
        });
    }

    fn save(&mut self) {
        let Some(o) = self.open.as_mut() else { return };
        o.project.info.modified_utc = chrono::Utc::now();
        let r = o.store.save(&o.project);
        match r {
            Ok(failed) => {
                o.dirty = false;
                match failed {
                    None => {
                        self.push_log(Level::Info, "Proyecto guardado (backup rotativo creado).")
                    }
                    Some(e) => self.push_log(
                        Level::Warn,
                        format!("Proyecto guardado, pero falló la copia de respaldo: {e}"),
                    ),
                }
            }
            Err(e) => self.push_log(Level::Error, format!("Error al guardar: {e}")),
        }
    }

    fn duplicate(&mut self) {
        let Some(o) = self.open.as_ref() else { return };
        let Some(parent) = rfd::FileDialog::new()
            .set_title("Carpeta destino de la copia")
            .pick_folder()
        else {
            return;
        };
        let name = format!("{} (copia)", o.project.info.name);
        let dest = parent.join(folder_name(&name));
        let r = o.store.duplicate_to(&o.project, &dest, &name);
        match r {
            Ok(()) => self.push_log(
                Level::Info,
                format!("Copia creada en {}, sin las corridas", dest.display()),
            ),
            Err(e) => self.push_log(Level::Error, format!("No se pudo duplicar: {e}")),
        }
    }

    fn close_project(&mut self) {
        self.terrain = crate::terrain_ui::TerrainUi::default();
        self.vector = crate::vector_ui::VectorUi::default();
        self.hydro = crate::hydro_ui::HydroUi::default();
        self.network = crate::network_ui::NetworkUi::default();
        self.surface = crate::surface_ui::SurfaceUi::default();
        self.playback = Default::default();
        self.view3d.reset();
        self.post = Default::default();
        self.edits = Default::default();
        if let Some(o) = self.open.take() {
            let root = o.store.root().display().to_string();
            // Sin respuesta a la recuperación, sigue disponible.
            let closed = match self.modal {
                Modal::Recovery => o.store.release(),
                _ => o.store.close(),
            };
            match closed {
                Ok(()) => self.push_log(Level::Info, format!("Proyecto cerrado: {root}")),
                Err(e) => self.push_log(Level::Error, format!("Error al cerrar: {e}")),
            }
        }
    }

    fn autosave_tick(&mut self) {
        let Some(o) = self.open.as_mut() else { return };
        if o.dirty && o.last_autosave.elapsed() >= AUTOSAVE_EVERY {
            o.last_autosave = Instant::now();
            if let Err(e) = o.store.autosave(&o.project) {
                self.push_log(Level::Warn, format!("Autoguardado falló: {e}"));
            }
        }
    }

    // ---------- SWMM vía worker ----------

    fn run_swmm(&mut self) {
        let Some(inp) = rfd::FileDialog::new()
            .set_title("Red SWMM (.inp con FLOW_UNITS CMS)")
            .add_filter("SWMM", &["inp"])
            .pick_file()
        else {
            return;
        };
        let out_dir = match self.open.as_ref() {
            Some(o) => o.store.root().join("runs").join("swmm"),
            None => std::env::temp_dir().join("HYDROSIM").join("runs"),
        };
        match worker::spawn_swmm(&inp, &out_dir) {
            Ok(rx) => {
                self.swmm = SwmmRun {
                    rx: Some(rx),
                    inp: Some(inp.clone()),
                    ..Default::default()
                };
                self.push_log(
                    Level::Info,
                    format!("Simulación SWMM lanzada: {}", inp.display()),
                );
            }
            Err(e) => self.push_log(Level::Error, format!("No se pudo lanzar el worker: {e}")),
        }
    }

    fn poll_worker(&mut self) {
        let mut msgs = Vec::new();
        if let Some(w) = &self.swmm.rx {
            while let Ok(m) = w.rx.try_recv() {
                msgs.push(m);
            }
        }
        for m in msgs {
            match &m {
                WorkerMessage::Started {
                    engine_version,
                    nodes,
                    links,
                } => {
                    self.swmm.started = Some((*engine_version, *nodes, *links));
                }
                WorkerMessage::Progress { elapsed_s } => self.swmm.progress_s = *elapsed_s,
                WorkerMessage::Finished {
                    routing_continuity_pct,
                    ..
                } => {
                    let lvl = if routing_continuity_pct.abs() > 1.0 {
                        Level::Warn
                    } else {
                        Level::Info
                    };
                    self.push_log(lvl, format!("SWMM terminado. Error de continuidad de ruteo {routing_continuity_pct:.3} %"));
                    self.swmm.result = Some(m.clone());
                    self.swmm.rx = None;
                }
                WorkerMessage::Failed { error } => {
                    self.push_log(Level::Error, format!("SWMM falló: {error}"));
                    self.swmm.result = Some(m.clone());
                    self.swmm.rx = None;
                }
                // Mensajes de la corrida 2D: los atiende `surface_ui`.
                _ => {}
            }
        }
    }

    // ---------- UI ----------

    fn menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Archivo", |ui| {
                if ui.button("Nuevo proyecto…").clicked() {
                    self.request(AfterDiscard::New);
                }
                if ui.button("Abrir proyecto…").clicked() {
                    self.request(AfterDiscard::Open);
                }
                ui.separator();
                let has = self.open.is_some();
                if ui
                    .add_enabled(has, egui::Button::new("Guardar").shortcut_text("Ctrl+S"))
                    .clicked()
                {
                    self.save();
                }
                if ui
                    .add_enabled(has, egui::Button::new("Duplicar proyecto…"))
                    .clicked()
                {
                    self.duplicate();
                }
                if ui
                    .add_enabled(has, egui::Button::new("Crear backup ahora"))
                    .clicked()
                    && let Some(o) = &self.open
                {
                    let r = o.store.backup();
                    match r {
                        Ok(p) => self.push_log(Level::Info, format!("Backup: {}", p.display())),
                        Err(e) => self.push_log(Level::Error, format!("Backup falló: {e}")),
                    }
                }
                if ui
                    .add_enabled(has, egui::Button::new("Cerrar proyecto"))
                    .clicked()
                {
                    self.request(AfterDiscard::Close);
                }
                ui.separator();
                if ui.button("Salir").clicked() {
                    self.request(AfterDiscard::Exit);
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Ver", |ui| {
                if ui.button("Restablecer distribución de paneles").clicked() {
                    self.reset_layout = true;
                }
            });
            ui.menu_button("Terreno", |ui| crate::terrain_ui::menu(self, ui));
            ui.menu_button("Geometría", |ui| crate::vector_ui::menu(self, ui));
            ui.menu_button("Red", |ui| crate::network_ui::menu(self, ui));
            ui.menu_button("Simulación", |ui| {
                if ui.button("Ejecutar red SWMM (.inp)…").clicked() {
                    self.run_swmm();
                }
            });
        });
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match &self.open {
                Some(o) => {
                    ui.label(&o.project.info.name);
                    ui.separator();
                    ui.label(o.project.info.crs.as_deref().unwrap_or("CRS: sin definir"));
                    ui.separator();
                    if o.dirty {
                        ui.label(RichText::new("cambios sin guardar").color(theme::WARN));
                    } else {
                        ui.label(RichText::new("guardado").color(theme::MUTED));
                    }
                }
                None => {
                    ui.label(RichText::new("Sin proyecto abierto").color(theme::MUTED));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("HYDROSIM {}", env!("CARGO_PKG_VERSION")))
                        .color(theme::MUTED),
                );
                if let Some(b) = crate::terrain_ui::busy_label(self) {
                    ui.separator();
                    ui.spinner();
                    ui.label(b);
                }
                if let Some(t) = crate::surface_ui::status(self) {
                    ui.separator();
                    ui.label(t);
                }
                if self.swmm.rx.is_some() {
                    ui.separator();
                    ui.label(format!("SWMM t = {:.0} s", self.swmm.progress_s));
                }
            });
        });
    }

    fn modals(&mut self, ctx: &egui::Context) {
        let mut next: Option<Modal> = None;
        let (dirty, running) = (self.is_dirty(), crate::surface_ui::running(self));
        match &mut self.modal {
            Modal::None => {}
            Modal::NewProject { name } => {
                let mut create = None;
                let mut cancel = false;
                dialog(ctx, "Nuevo proyecto", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Nombre");
                        ui.text_edit_singleline(name);
                    });
                    ui.label(
                        RichText::new("Se creará una carpeta .hsim en la ubicación elegida.")
                            .color(theme::MUTED),
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !name.trim().is_empty(),
                                egui::Button::new("Elegir carpeta y crear"),
                            )
                            .clicked()
                        {
                            create = Some(name.trim().to_string());
                        }
                        if ui.button("Cancelar").clicked() {
                            cancel = true;
                        }
                    });
                });
                if let Some(n) = create {
                    self.modal = Modal::None;
                    self.create_project(n);
                    return;
                }
                if cancel {
                    next = Some(Modal::None);
                }
            }
            Modal::Recovery => {
                let mut choice = None;
                dialog(ctx, "Recuperación", |ui| {
                    ui.label("Hay un autoguardado más reciente que el último guardado.");
                    ui.label("¿Recuperar esos cambios? (El archivo guardado no se modifica hasta que guardes.)");
                    ui.horizontal(|ui| {
                        if ui.button("Recuperar").clicked() {
                            choice = Some(true);
                        }
                        if ui.button("Descartar").clicked() {
                            choice = Some(false);
                        }
                    });
                });
                if let Some(c) = choice {
                    next = Some(Modal::None);
                    if c && let Some(o) = self.open.take() {
                        match o.store.load_recovery() {
                            Ok(p) => {
                                self.adopt(o.store, p);
                                if let Some(o) = &mut self.open {
                                    o.dirty = true;
                                }
                                self.push_log(
                                    Level::Info,
                                    "Cambios recuperados del autoguardado (sin guardar).",
                                );
                            }
                            Err(e) => {
                                let file = o.store.recovery_file();
                                self.open = Some(o);
                                self.push_log(
                                    Level::Error,
                                    format!(
                                        "No se pudo recuperar: {e}. Copiá {} antes de guardar: \
                                         al guardar se borra.",
                                        file.display()
                                    ),
                                )
                            }
                        }
                    }
                }
            }
            Modal::Remove(item) => {
                let item = *item;
                let mut choice = None;
                let name = (self.open.as_ref()).and_then(|o| item.name(&o.project));
                dialog(ctx, "Quitar del proyecto", |ui| {
                    ui.label(format!("¿Quitar '{}'?", name.unwrap_or("?")));
                    ui.label(
                        RichText::new("No se puede deshacer. Las corridas ya hechas no cambian.")
                            .color(theme::MUTED),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Quitar").clicked() {
                            choice = Some(true);
                        }
                        if ui.button("Cancelar").clicked() {
                            choice = Some(false);
                        }
                    });
                });
                if let Some(yes) = choice {
                    self.modal = Modal::None;
                    if yes {
                        crate::edits::remove(self, item);
                    }
                    return;
                }
            }
            Modal::ConfirmDiscard { then } => {
                let then = *then;
                let mut choice = None;
                let title = if dirty {
                    "Cambios sin guardar"
                } else {
                    "Simulación en curso"
                };
                dialog(ctx, title, |ui| {
                    if dirty {
                        ui.label("El proyecto tiene cambios sin guardar.");
                    }
                    if running {
                        ui.label("Hay una simulación 2D en curso: se va a cancelar.");
                    }
                    ui.horizontal(|ui| {
                        if dirty && ui.button("Guardar").clicked() {
                            choice = Some(0);
                        }
                        let go = if dirty {
                            "Descartar cambios"
                        } else {
                            "Cancelar simulación y seguir"
                        };
                        if ui.button(go).clicked() {
                            choice = Some(1);
                        }
                        if ui.button("Volver").clicked() {
                            choice = Some(2);
                        }
                    });
                });
                if let Some(c) = choice {
                    self.modal = Modal::None;
                    match c {
                        0 => {
                            self.save();
                            if !self.is_dirty() {
                                self.perform(then);
                            }
                        }
                        1 => {
                            if let Some(o) = self.open.as_mut() {
                                o.dirty = false;
                            }
                            self.perform(then);
                        }
                        _ => {}
                    }
                    if self.allow_exit {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    return;
                }
            }
        }
        if let Some(n) = next {
            self.modal = n;
        }
    }
}

impl eframe::App for HydrosimApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.state.gpu.save(storage);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let render_state = frame.wgpu_render_state().cloned();
        let st = &mut self.state;
        st.poll_worker();
        crate::terrain_ui::poll(st);
        crate::vector_ui::poll(st);
        crate::hydro_ui::poll(st);
        crate::playback::poll(st, &ctx);
        crate::surface_ui::poll(st, &ctx);
        crate::post_ui::poll(st);
        crate::gpu_ui::poll(st);
        crate::view3d::record(st, &ctx, render_state.as_ref());
        if crate::terrain_ui::busy_label(st).is_some()
            || st.vector.busy
            || crate::hydro_ui::busy(st)
            || crate::surface_ui::busy(st)
            || crate::playback::busy(st)
            || crate::post_ui::busy(st)
            || st.gpu.busy()
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        st.autosave_tick();
        if st.swmm.rx.is_some() || st.is_dirty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        let free = matches!(st.modal, Modal::None);
        if free && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            st.save();
        }
        if free && !ctx.text_edit_focused() {
            let (undo, redo) = ctx.input_mut(|i| {
                let redo = i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::Z,
                ) || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y);
                (i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z), redo)
            });
            if undo || redo {
                let tab = self.dock.find_active_focused().map(|(_, t)| *t);
                // Deshace lo de la pestaña en uso; en la Vista 2D, lo que se
                // está editando.
                if matches!(tab, Some(Tab::Hydrology | Tab::Surface)) {
                    crate::edits::undo_redo(st, undo);
                } else if tab == Some(Tab::Network) || crate::network_ui::editing(st) {
                    crate::network_ui::undo_redo(st, undo);
                } else {
                    crate::vector_ui::undo_redo(st, undo);
                }
            }
        }

        // Cierre de ventana: no perder cambios.
        if ctx.input(|i| i.viewport().close_requested()) && !st.allow_exit {
            if st.is_dirty() || crate::surface_ui::running(st) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                st.modal = Modal::ConfirmDiscard {
                    then: AfterDiscard::Exit,
                };
            } else {
                st.close_project();
                st.allow_exit = true;
            }
        }

        egui::Panel::top("menu").show(ui, |ui| st.menu(ui));
        egui::Panel::bottom("status")
            .exact_size(22.0)
            .show(ui, |ui| st.status_bar(ui));

        if std::mem::take(&mut st.reset_layout) {
            self.dock = default_layout();
        }
        egui::CentralPanel::default().show(ui, |ui| {
            DockArea::new(&mut self.dock)
                .style(Style::from_egui(ui.style()))
                .show_close_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_inside(
                    ui,
                    &mut Viewer {
                        app: &mut self.state,
                        render_state: render_state.as_ref(),
                    },
                );
        });

        self.state.modals(&ctx);
        crate::terrain_ui::modals(&mut self.state, &ctx);
        crate::vector_ui::modals(&mut self.state, &ctx);
        crate::network_ui::modals(&mut self.state, &ctx);
    }

    fn on_exit(&mut self) {
        self.state.close_project();
    }
}

/// Diálogo que tapa el resto de la ventana hasta que se responde.
fn dialog(ctx: &egui::Context, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
        ui.set_max_width(460.0);
        ui.label(RichText::new(title).strong());
        ui.separator();
        body(ui);
    });
}

/// Visor de pestañas.
struct Viewer<'a> {
    app: &'a mut AppState,
    render_state: Option<&'a eframe::egui_wgpu::RenderState>,
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        tab.title().into()
    }

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::unique(("hydrosim_tab", tab.title()))
    }

    fn is_closeable(&self, _tab: &Tab) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        let app = &mut *self.app;
        match tab {
            Tab::ProjectTree => project_tree(app, ui),
            Tab::Properties => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Primero lo que se está editando en la Vista 2D.
                        crate::network_ui::properties(app, ui);
                        properties(app, ui);
                        crate::terrain_ui::properties(app, ui);
                        crate::vector_ui::properties(app, ui);
                    });
            }
            Tab::Simulation => simulation(app, ui),
            Tab::Activity => activity(app, ui),
            Tab::View2D => crate::terrain_ui::view2d(app, ui),
            Tab::View3D => crate::view3d::view(app, ui, self.render_state),
            Tab::Hydrology => crate::edits::watch(app, ui, crate::hydro_ui::panel),
            Tab::Network => crate::network_ui::panel(app, ui),
            Tab::Surface => crate::edits::watch(app, ui, crate::surface_ui::panel),
            Tab::Layers => crate::terrain_ui::layers_panel(app, ui),
            Tab::Results => crate::surface_ui::results(app, ui),
            Tab::Timeline => crate::playback::panel(app, ui),
        }
    }
}

fn project_tree(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(o) = app.open.as_mut() else {
        ui.label(RichText::new("Sin proyecto. Archivo > Nuevo / Abrir.").color(theme::MUTED));
        return;
    };
    egui::CollapsingHeader::new(RichText::new(&o.project.info.name).strong())
        .default_open(true)
        .show(ui, |ui| {
            egui::CollapsingHeader::new(format!("Terreno ({})", o.project.terrains.len()))
                .default_open(true)
                .show(ui, |ui| {
                    for t in &o.project.terrains {
                        ui.label(&t.name);
                    }
                });
            egui::CollapsingHeader::new(format!("Geometría ({})", o.project.vectors.len()))
                .default_open(true)
                .show(ui, |ui| {
                    for v in &o.project.vectors {
                        ui.label(format!("{} ({})", v.name, v.features.len()));
                    }
                });
            let p = &o.project;
            let names = |ui: &mut egui::Ui, title: &str, items: Vec<&String>| {
                egui::CollapsingHeader::new(format!("{title} ({})", items.len()))
                    .id_salt(title)
                    .show(ui, |ui| {
                        for n in items {
                            ui.label(n);
                        }
                    });
            };
            names(
                ui,
                "Materiales",
                p.materials.iter().map(|m| &m.name).collect(),
            );
            names(ui, "Tormentas", p.storms.iter().map(|s| &s.name).collect());
            names(
                ui,
                "Subcuencas",
                p.subcatchments.iter().map(|s| &s.name).collect(),
            );
            names(
                ui,
                "Modelos 2D",
                p.surface_models.iter().map(|s| &s.name).collect(),
            );
            names(
                ui,
                "Redes de drenaje",
                p.networks.iter().map(|n| &n.name).collect(),
            );
        });
}

fn properties(app: &mut AppState, ui: &mut egui::Ui) {
    let Some(o) = app.open.as_mut() else {
        ui.label(RichText::new("Nada seleccionado.").color(theme::MUTED));
        return;
    };
    let mut changed = false;
    egui::Grid::new("props")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Nombre");
            changed |= ui.text_edit_singleline(&mut o.project.info.name).changed();
            ui.end_row();
            ui.label("Autor");
            changed |= ui
                .text_edit_singleline(&mut o.project.info.author)
                .changed();
            ui.end_row();
            ui.label("Descripción");
            changed |= ui
                .text_edit_multiline(&mut o.project.info.description)
                .changed();
            ui.end_row();
            ui.label("Id");
            ui.label(
                RichText::new(o.project.info.id.to_string())
                    .monospace()
                    .color(theme::MUTED),
            );
            ui.end_row();
            ui.label("Creado (UTC)");
            ui.label(
                o.project
                    .info
                    .created_utc
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
            );
            ui.end_row();
        });
    if let Err(e) = o.project.validate() {
        ui.label(RichText::new(format!("No se puede guardar: {e}")).color(theme::ERROR));
    }
    if changed {
        o.dirty = true;
    }
}

fn simulation(app: &mut AppState, ui: &mut egui::Ui) {
    ui.label(RichText::new("Red de drenaje 1D — EPA SWMM 5.2.4").strong());
    ui.label(
        RichText::new("Ejecuta un .inp existente tal como está, sin superficie. La red del proyecto se simula desde Superficie 2D.")
            .color(theme::MUTED),
    );
    let running = app.swmm.rx.is_some();
    if ui
        .add_enabled(!running, egui::Button::new("Ejecutar .inp…"))
        .clicked()
    {
        app.run_swmm();
    }
    if let Some(inp) = &app.swmm.inp {
        ui.label(format!("Archivo: {}", inp.display()));
    }
    if let Some((v, n, l)) = app.swmm.started {
        ui.label(format!("Motor {v} · {n} nodos · {l} enlaces"));
    }
    if running {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("t = {:.0} s", app.swmm.progress_s));
        });
    }
    match &app.swmm.result {
        Some(WorkerMessage::Finished {
            steps,
            elapsed_s,
            runoff_continuity_pct,
            routing_continuity_pct,
            report,
        }) => {
            ui.separator();
            egui::Grid::new("swmm_res").num_columns(2).show(ui, |ui| {
                ui.label("Pasos");
                ui.label(steps.to_string());
                ui.end_row();
                ui.label("Duración simulada");
                ui.label(format!("{:.0} s", elapsed_s));
                ui.end_row();
                ui.label("Continuidad escorrentía");
                ui.label(pct(*runoff_continuity_pct));
                ui.end_row();
                ui.label("Continuidad ruteo");
                ui.label(pct(*routing_continuity_pct));
                ui.end_row();
                ui.label("Reporte");
                ui.label(RichText::new(report.display().to_string()).monospace());
                ui.end_row();
            });
        }
        Some(WorkerMessage::Failed { error }) => {
            ui.label(RichText::new(error).color(theme::ERROR));
        }
        _ => {}
    }
}

fn pct(v: f32) -> RichText {
    let c = if v.abs() <= 1.0 {
        theme::OK
    } else if v.abs() <= 5.0 {
        theme::WARN
    } else {
        theme::ERROR
    };
    RichText::new(format!("{v:.3} %")).color(c)
}

fn activity(app: &mut AppState, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical()
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for l in &app.log {
                let color = match l.level {
                    Level::Info => ui.visuals().text_color(),
                    Level::Warn => theme::WARN,
                    Level::Error => theme::ERROR,
                };
                ui.label(
                    RichText::new(format!("{}  {}", l.time, l.text))
                        .monospace()
                        .color(color),
                );
            }
        });
}

fn default_layout() -> DockState<Tab> {
    let mut d = DockState::new(vec![
        Tab::View2D,
        Tab::View3D,
        Tab::Hydrology,
        Tab::Network,
        Tab::Surface,
    ]);
    let s = d.main_surface_mut();
    let [center, _left] =
        s.split_left(NodeIndex::root(), 0.18, vec![Tab::ProjectTree, Tab::Layers]);
    let [center, _right] = s.split_right(center, 0.75, vec![Tab::Properties, Tab::Simulation]);
    let [_center, _bottom] = s.split_below(
        center,
        0.72,
        vec![Tab::Activity, Tab::Timeline, Tab::Results],
    );
    d
}

/// Nombre de carpeta para un proyecto: sin lo que Windows no admite.
fn folder_name(project: &str) -> String {
    let safe: String = project
        .chars()
        .map(|c| match c {
            ' ' | '-' | '_' | '(' | ')' => c,
            c if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    format!("{}.{PACKAGE_EXT}", safe.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_valid_on_windows() {
        assert_eq!(folder_name("Barrio A/B: norte "), "Barrio A_B_ norte.hsim");
        assert_eq!(folder_name("Ñandú (copia)"), "Ñandú (copia).hsim");
    }
}
