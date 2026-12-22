//! Edición con deshacer/rehacer. Cada edición guarda el estado anterior y
//! posterior de los elementos afectados, así deshacer es exacto.

use hs_model::vector::{Feature, FeatureClass, Geometry, VectorLayer, Vertex};

/// Id de capa como texto, para no acoplar este módulo a `uuid`.
type LayerId = String;

/// Cambio sobre un elemento: `None` = no existe (alta o baja).
#[derive(Debug, Clone, PartialEq)]
struct Change {
    id: u64,
    before: Option<Feature>,
    after: Option<Feature>,
}

/// Edición atómica (puede tocar varios elementos).
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub label: String,
    layer: LayerId,
    changes: Vec<Change>,
}

/// Historial de ediciones de un proyecto.
#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

/// Máximo de pasos que se conservan para deshacer.
pub const MAX_UNDO: usize = 500;

impl History {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }
    /// Olvida las ediciones de una capa que se quitó. Las demás no dependen de
    /// ellas.
    pub fn forget(&mut self, layer: &str) {
        self.undo.retain(|e| e.layer != layer);
        self.redo.retain(|e| e.layer != layer);
    }

    fn record(&mut self, e: Edit) {
        self.undo.push(e);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Deshace sobre `layers`. Devuelve la etiqueta deshecha.
    pub fn undo(&mut self, layers: &mut [VectorLayer]) -> Option<String> {
        let e = self.undo.pop()?;
        let layer = layers.iter_mut().find(|l| l.id.to_string() == e.layer)?;
        for c in e.changes.iter().rev() {
            set(layer, c.id, c.before.clone());
        }
        let label = e.label.clone();
        self.redo.push(e);
        Some(label)
    }

    /// Rehace sobre `layers`. Devuelve la etiqueta rehecha.
    pub fn redo(&mut self, layers: &mut [VectorLayer]) -> Option<String> {
        let e = self.redo.pop()?;
        let layer = layers.iter_mut().find(|l| l.id.to_string() == e.layer)?;
        for c in &e.changes {
            set(layer, c.id, c.after.clone());
        }
        let label = e.label.clone();
        self.undo.push(e);
        Some(label)
    }

    /// Agrega un elemento nuevo. Devuelve su id.
    pub fn add(
        &mut self,
        layer: &mut VectorLayer,
        class: FeatureClass,
        geometry: Geometry,
        label: &str,
    ) -> u64 {
        let id = layer.push(class, String::new(), geometry, false);
        let after = layer.feature(id).cloned();
        self.record(Edit {
            label: label.into(),
            layer: layer.id.to_string(),
            changes: vec![Change {
                id,
                before: None,
                after,
            }],
        });
        id
    }

    /// Borra elementos.
    pub fn delete(&mut self, layer: &mut VectorLayer, ids: &[u64]) -> usize {
        let mut changes = Vec::new();
        for &id in ids {
            if let Some(f) = layer.feature(id).cloned() {
                set(layer, id, None);
                changes.push(Change {
                    id,
                    before: Some(f),
                    after: None,
                });
            }
        }
        let n = changes.len();
        if n > 0 {
            self.record(Edit {
                label: format!("Borrar {n} elemento(s)"),
                layer: layer.id.to_string(),
                changes,
            });
        }
        n
    }

    /// Modifica un elemento con `f`; registra sólo si cambió.
    pub fn modify(
        &mut self,
        layer: &mut VectorLayer,
        id: u64,
        label: &str,
        f: impl FnOnce(&mut Feature),
    ) -> bool {
        let Some(before) = layer.feature(id).cloned() else {
            return false;
        };
        let mut after = before.clone();
        f(&mut after);
        if after == before {
            return false;
        }
        set(layer, id, Some(after.clone()));
        self.record(Edit {
            label: label.into(),
            layer: layer.id.to_string(),
            changes: vec![Change {
                id,
                before: Some(before),
                after: Some(after),
            }],
        });
        true
    }

    /// Mueve el vértice `index` (según [`Geometry::vertices`]) a `to`.
    pub fn move_vertex(
        &mut self,
        layer: &mut VectorLayer,
        id: u64,
        index: usize,
        to: [f64; 2],
    ) -> bool {
        self.modify(layer, id, "Mover vértice", |f| {
            if let Some(v) = vertex_mut(&mut f.geometry, index) {
                v[0] = to[0];
                v[1] = to[1];
            }
        })
    }

    /// Inserta un vértice después del índice `after_index` (sobre una arista).
    pub fn insert_vertex(
        &mut self,
        layer: &mut VectorLayer,
        id: u64,
        after_index: usize,
        at: [f64; 2],
    ) -> bool {
        self.modify(layer, id, "Insertar vértice", |f| {
            insert_after(&mut f.geometry, after_index, at);
        })
    }

    /// Cambia la clase hidráulica de varios elementos en una sola edición.
    pub fn set_class(&mut self, layer: &mut VectorLayer, ids: &[u64], class: FeatureClass) {
        let mut changes = Vec::new();
        for &id in ids {
            if let Some(before) = layer.feature(id).cloned()
                && before.class != class
            {
                let mut after = before.clone();
                after.class = class;
                set(layer, id, Some(after.clone()));
                changes.push(Change {
                    id,
                    before: Some(before),
                    after: Some(after),
                });
            }
        }
        if !changes.is_empty() {
            self.record(Edit {
                label: format!("Clasificar como {}", class.label()),
                layer: layer.id.to_string(),
                changes,
            });
        }
    }
}

/// Aplica el estado `f` al elemento `id` (alta, cambio o baja), conservando
/// el orden: un elemento restaurado vuelve a su posición por id.
fn set(layer: &mut VectorLayer, id: u64, f: Option<Feature>) {
    let pos = layer.features.iter().position(|x| x.id == id);
    match (pos, f) {
        (Some(i), Some(f)) => layer.features[i] = f,
        (Some(i), None) => {
            layer.features.remove(i);
        }
        (None, Some(f)) => {
            let i = layer.features.partition_point(|x| x.id < id);
            layer.features.insert(i, f);
            layer.next_feature_id = layer.next_feature_id.max(id + 1);
        }
        (None, None) => {}
    }
}

/// Acceso mutable al vértice `index` según el orden de `vertices()`.
pub fn vertex_mut(g: &mut Geometry, mut index: usize) -> Option<&mut Vertex> {
    match g {
        Geometry::Point(p) => (index == 0).then_some(p),
        Geometry::LineString(v) => v.get_mut(index),
        Geometry::Polygon { exterior, holes } => {
            if index < exterior.len() {
                return exterior.get_mut(index);
            }
            index -= exterior.len();
            for h in holes {
                if index < h.len() {
                    return h.get_mut(index);
                }
                index -= h.len();
            }
            None
        }
    }
}

fn insert_after(g: &mut Geometry, mut index: usize, at: [f64; 2]) {
    let z_of = |v: &[Vertex], i: usize| v.get(i).map_or(0.0, |p| p[2]);
    match g {
        Geometry::Point(_) => {}
        Geometry::LineString(v) => {
            if index < v.len() {
                let z = z_of(v, index);
                v.insert(index + 1, [at[0], at[1], z]);
            }
        }
        Geometry::Polygon { exterior, holes } => {
            if index < exterior.len() {
                let z = z_of(exterior, index);
                exterior.insert(index + 1, [at[0], at[1], z]);
                return;
            }
            index -= exterior.len();
            for h in holes {
                if index < h.len() {
                    let z = z_of(h, index);
                    h.insert(index + 1, [at[0], at[1], z]);
                    return;
                }
                index -= h.len();
            }
        }
    }
}
