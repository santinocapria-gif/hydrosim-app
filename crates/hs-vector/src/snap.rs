//! Referencia a objetos (snapping) en planta.

use crate::algo::{closest_on_segment, dist};
use hs_model::vector::{Geometry, VectorLayer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapKind {
    /// Vértice existente.
    Vertex,
    /// Punto sobre una arista.
    Edge,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snap {
    pub point: [f64; 2],
    pub kind: SnapKind,
    pub feature: u64,
    /// Índice del vértice (o del primer vértice de la arista) en la
    /// secuencia de [`Geometry::vertices`].
    pub index: usize,
}

/// Qué ignorar al buscar (p. ej. el vértice que se está arrastrando).
#[derive(Debug, Clone, Copy, Default)]
pub struct SnapExclude {
    pub feature: Option<u64>,
    pub vertex: Option<usize>,
}

/// Aristas de una geometría como pares de índices sobre `vertices()`.
pub fn edges(g: &Geometry) -> Vec<(usize, usize)> {
    let ring_edges = |start: usize, n: usize, closed: bool| {
        let m = if closed { n } else { n.saturating_sub(1) };
        (0..m)
            .map(move |i| (start + i, start + (i + 1) % n))
            .collect::<Vec<_>>()
    };
    match g {
        Geometry::Point(_) => Vec::new(),
        Geometry::LineString(v) => ring_edges(0, v.len(), false),
        Geometry::Polygon { exterior, holes } => {
            let mut e = ring_edges(0, exterior.len(), true);
            let mut start = exterior.len();
            for h in holes {
                e.extend(ring_edges(start, h.len(), true));
                start += h.len();
            }
            e
        }
    }
}

/// Busca el mejor punto de referencia dentro de `tol` (unidades del CRS).
/// Prioriza vértices sobre aristas.
pub fn snap(layers: &[&VectorLayer], p: [f64; 2], tol: f64, ex: SnapExclude) -> Option<Snap> {
    let mut best_v: Option<(f64, Snap)> = None;
    let mut best_e: Option<(f64, Snap)> = None;
    for layer in layers {
        for f in &layer.features {
            let Some(b) = f.geometry.bounds() else {
                continue;
            };
            if p[0] < b[0] - tol || p[0] > b[2] + tol || p[1] < b[1] - tol || p[1] > b[3] + tol {
                continue;
            }
            let verts: Vec<_> = f.geometry.vertices().copied().collect();
            for (i, v) in verts.iter().enumerate() {
                if ex.feature == Some(f.id) && ex.vertex == Some(i) {
                    continue;
                }
                let d = dist(p, [v[0], v[1]]);
                if d <= tol && best_v.is_none_or(|(bd, _)| d < bd) {
                    best_v = Some((
                        d,
                        Snap {
                            point: [v[0], v[1]],
                            kind: SnapKind::Vertex,
                            feature: f.id,
                            index: i,
                        },
                    ));
                }
            }
            for (i, j) in edges(&f.geometry) {
                if ex.feature == Some(f.id) && ex.vertex.is_some_and(|k| k == i || k == j) {
                    continue;
                }
                let (q, _) = closest_on_segment(p, verts[i], verts[j]);
                let d = dist(p, q);
                if d <= tol && best_e.is_none_or(|(bd, _)| d < bd) {
                    best_e = Some((
                        d,
                        Snap {
                            point: q,
                            kind: SnapKind::Edge,
                            feature: f.id,
                            index: i,
                        },
                    ));
                }
            }
        }
    }
    best_v.or(best_e).map(|(_, s)| s)
}
