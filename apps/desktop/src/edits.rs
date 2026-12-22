//! Deshacer en Hidrología y Superficie 2D, y baja de capas y redes.
//!
//! La geometría y la red tienen su propio historial. Quitar una capa entera no
//! se deshace: se confirma, y no se permite si algo la usa.

use crate::app::AppState;
use eframe::egui;
use hs_model::Project;
use hs_model::hydrology::{Material, Storm, Subcatchment};
use hs_model::surface::SurfaceModel;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Estados que se pueden deshacer.
const HISTORY: usize = 100;
/// Cambios seguidos, como arrastrar un número o escribir, cuentan como uno.
const COALESCE: Duration = Duration::from_millis(1200);

/// Lo que se edita en esas dos pestañas.
#[derive(Debug, Clone, PartialEq)]
struct Data {
    materials: Vec<Material>,
    storms: Vec<Storm>,
    subcatchments: Vec<Subcatchment>,
    models: Vec<SurfaceModel>,
}

impl Data {
    fn of(p: &Project) -> Self {
        Self {
            materials: p.materials.clone(),
            storms: p.storms.clone(),
            subcatchments: p.subcatchments.clone(),
            models: p.surface_models.clone(),
        }
    }

    fn put(self, p: &mut Project) {
        p.materials = self.materials;
        p.storms = self.storms;
        p.subcatchments = self.subcatchments;
        p.surface_models = self.models;
    }

    /// Mismos elementos, aunque alguno haya cambiado por dentro.
    fn same_items(&self, o: &Self) -> bool {
        self.materials
            .iter()
            .map(|m| m.id)
            .eq(o.materials.iter().map(|m| m.id))
            && self
                .storms
                .iter()
                .map(|m| m.id)
                .eq(o.storms.iter().map(|m| m.id))
            && (self.subcatchments.iter().map(|m| m.id)).eq(o.subcatchments.iter().map(|m| m.id))
            && self
                .models
                .iter()
                .map(|m| m.id)
                .eq(o.models.iter().map(|m| m.id))
    }
}

#[derive(Default)]
pub(crate) struct Edits {
    undo: Vec<Data>,
    redo: Vec<Data>,
    last: Option<Instant>,
}

impl Edits {
    /// Anota el paso de `before` a `after`.
    fn record(&mut self, before: Data, after: &Data, now: Instant) {
        if before == *after {
            return;
        }
        let follows = self.last.is_some_and(|t| now - t < COALESCE);
        if !(follows && before.same_items(after)) {
            self.undo.push(before);
            if self.undo.len() > HISTORY {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last = Some(now);
    }

    fn step(&mut self, p: &mut Project, undo: bool) -> bool {
        let (from, to) = if undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(state) = from.pop() else {
            return false;
        };
        to.push(Data::of(p));
        state.put(p);
        self.last = None;
        true
    }
}

pub(crate) fn undo_redo(app: &mut AppState, undo: bool) {
    let Some(o) = app.open.as_mut() else { return };
    if app.edits.step(&mut o.project, undo) {
        o.dirty = true;
    }
}

/// Dibuja un panel de edición y anota lo que cambió.
pub(crate) fn watch(
    app: &mut AppState,
    ui: &mut egui::Ui,
    panel: fn(&mut AppState, &mut egui::Ui),
) {
    let e = &app.edits;
    let (undo, redo) = (!e.undo.is_empty(), !e.redo.is_empty());
    let mut step = None;
    if app.open.is_some() {
        ui.horizontal(|ui| {
            for (on, back, name, keys) in [
                (undo, true, "Deshacer", "Ctrl+Z"),
                (redo, false, "Rehacer", "Ctrl+Y"),
            ] {
                let r = ui.add_enabled(on, egui::Button::new(name).small());
                if r.on_hover_text(keys).clicked() {
                    step = Some(back);
                }
            }
        });
    }
    if let Some(back) = step {
        undo_redo(app, back);
    }
    let before = app.open.as_ref().map(|o| Data::of(&o.project));
    panel(app, ui);
    if let (Some(before), Some(o)) = (before, &app.open) {
        app.edits
            .record(before, &Data::of(&o.project), Instant::now());
    }
}

/// Elemento del proyecto que se puede quitar entero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Item {
    Terrain(Uuid),
    Vector(Uuid),
    Network(Uuid),
}

impl Item {
    fn id(self) -> Uuid {
        match self {
            Self::Terrain(id) | Self::Vector(id) | Self::Network(id) => id,
        }
    }

    pub(crate) fn name(self, p: &Project) -> Option<&str> {
        match self {
            Self::Terrain(id) => p.terrains.iter().find(|t| t.id == id).map(|t| &t.name),
            Self::Vector(id) => p.vectors.iter().find(|t| t.id == id).map(|t| &t.name),
            Self::Network(id) => p.networks.iter().find(|t| t.id == id).map(|t| &t.name),
        }
        .map(String::as_str)
    }
}

/// Botón que pide confirmación; apagado si algo usa el elemento.
pub(crate) fn remove_button(app: &mut AppState, ui: &mut egui::Ui, item: Item) {
    let Some(o) = &app.open else { return };
    let users = o.project.users(item.id());
    let r = ui
        .add_enabled(users.is_empty(), egui::Button::new("Quitar del proyecto…"))
        .on_disabled_hover_text(format!("En uso por: {}", users.join(", ")));
    if r.clicked() {
        app.ask_removal(item);
    }
}

pub(crate) fn remove(app: &mut AppState, item: Item) {
    let Some(o) = &app.open else { return };
    let Some(name) = item.name(&o.project).map(String::from) else {
        return;
    };
    match item {
        Item::Terrain(id) => crate::terrain_ui::remove_layer(app, id),
        Item::Vector(id) => crate::vector_ui::remove_layer(app, id),
        Item::Network(id) => crate::network_ui::remove_network(app, id),
    }
    // Deshacer podría traer de vuelta un modelo que usaba lo que se quitó.
    app.edits = Edits::default();
    app.push_log(crate::app::Level::Info, format!("Se quitó '{name}'."));
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_model::hydrology::InfiltrationModel;

    fn material(name: &str) -> Material {
        Material {
            id: Uuid::new_v4(),
            name: name.into(),
            manning_n: 0.02,
            depression_m: 0.0,
            infiltration: InfiltrationModel::Impervious,
            source: String::new(),
        }
    }

    #[test]
    fn typing_is_one_step_and_adding_is_another() {
        let mut p = Project::new("P");
        let mut e = Edits::default();
        let mut now = Instant::now();
        let mut change = |p: &mut Project, e: &mut Edits, wait, f: &dyn Fn(&mut Project)| {
            now += Duration::from_millis(wait);
            let before = Data::of(p);
            f(p);
            e.record(before, &Data::of(p), now);
        };
        change(&mut p, &mut e, 0, &|p| p.materials.push(material("A")));
        for n in ["A1", "A12", "A123"] {
            change(&mut p, &mut e, 100, &|p| p.materials[0].name = n.into());
        }
        // Sin cambios no hay paso.
        change(&mut p, &mut e, 100, &|_| {});
        change(&mut p, &mut e, 100, &|p| p.materials.push(material("B")));
        change(&mut p, &mut e, 5000, &|p| p.materials[1].manning_n = 0.03);

        assert!(e.step(&mut p, true));
        assert_eq!(p.materials[1].manning_n, 0.02);
        assert!(e.step(&mut p, true));
        assert_eq!(p.materials.len(), 1);
        assert_eq!(p.materials[0].name, "A123");
        assert!(e.step(&mut p, true));
        assert!(p.materials.is_empty());
        assert!(!e.step(&mut p, true));
        for _ in 0..3 {
            assert!(e.step(&mut p, false));
        }
        assert_eq!(p.materials[1].manning_n, 0.03);
        assert!(!e.step(&mut p, false));
    }
}
