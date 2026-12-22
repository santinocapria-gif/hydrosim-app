//! Validación de geometrías antes de usarlas en la malla (Fase 3).

use crate::algo::{ring_self_intersection, signed_area};
use hs_model::vector::{Geometry, Vertex};

/// Problema encontrado en una geometría.
#[derive(Debug, Clone, PartialEq)]
pub enum Issue {
    TooFewVertices { needed: usize, found: usize },
    ZeroArea,
    SelfIntersection { edge_a: usize, edge_b: usize },
    DuplicateVertex { index: usize },
    NonFinite,
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Issue::TooFewVertices { needed, found } => {
                write!(f, "tiene {found} vértices; necesita al menos {needed}")
            }
            Issue::ZeroArea => write!(f, "área nula"),
            Issue::SelfIntersection { edge_a, edge_b } => {
                write!(f, "se autointersecta (aristas {edge_a} y {edge_b})")
            }
            Issue::DuplicateVertex { index } => write!(f, "vértice {index} repetido"),
            Issue::NonFinite => write!(f, "coordenadas no finitas"),
        }
    }
}

fn duplicates(v: &[Vertex], closed: bool, issues: &mut Vec<Issue>) {
    let n = v.len();
    let m = if closed { n } else { n.saturating_sub(1) };
    for i in 0..m {
        let (a, b) = (v[i], v[(i + 1) % n]);
        if a[0] == b[0] && a[1] == b[1] {
            issues.push(Issue::DuplicateVertex { index: (i + 1) % n });
        }
    }
}

/// Valida una geometría. Lista vacía = válida.
pub fn validate(g: &Geometry) -> Vec<Issue> {
    let mut issues = extent(g);
    if let Geometry::Polygon { exterior, holes } = g
        && !issues.contains(&Issue::NonFinite)
    {
        issues.extend(
            std::iter::once(exterior)
                .chain(holes)
                .filter_map(|r| ring_self_intersection(r))
                .map(|(edge_a, edge_b)| Issue::SelfIntersection { edge_a, edge_b }),
        );
    }
    issues
}

/// Todo menos los cruces: vértices suficientes, distintos y con extensión.
pub fn extent(g: &Geometry) -> Vec<Issue> {
    let mut issues = Vec::new();
    if g.vertices().any(|v| !v.iter().all(|c| c.is_finite())) {
        issues.push(Issue::NonFinite);
        return issues;
    }
    match g {
        Geometry::Point(_) => {}
        Geometry::LineString(v) => {
            if v.len() < 2 {
                issues.push(Issue::TooFewVertices {
                    needed: 2,
                    found: v.len(),
                });
            }
            duplicates(v, false, &mut issues);
        }
        Geometry::Polygon { exterior, holes } => {
            for ring in std::iter::once(exterior).chain(holes) {
                if ring.len() < 3 {
                    issues.push(Issue::TooFewVertices {
                        needed: 3,
                        found: ring.len(),
                    });
                    continue;
                }
                duplicates(ring, true, &mut issues);
                if signed_area(ring).abs() < 1e-12 {
                    issues.push(Issue::ZeroArea);
                }
            }
        }
    }
    issues
}
