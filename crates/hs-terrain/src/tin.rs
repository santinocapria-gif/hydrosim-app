//! TIN (triangulación de Delaunay) y rasterización por interpolación lineal.
//!
//! Interpolación lineal sobre triángulos de Delaunay (método estándar de
//! superficies TIN). `max_edge` deja como NoData los triángulos con alguna
//! arista mayor al límite, para no interpolar a través de huecos o fuera del
//! área relevada (envolvente cóncava aproximada).

use crate::TopoPoint;
use hs_core::{HsError, HsResult};
use hs_gis::{Crs, GeoTransform, Raster};
use rayon::prelude::*;
use spade::{DelaunayTriangulation, HasPosition, Point2, Triangulation};

#[derive(Clone, Copy)]
struct V {
    p: Point2<f64>,
    z: f64,
}

impl HasPosition for V {
    type Scalar = f64;
    fn position(&self) -> Point2<f64> {
        self.p
    }
}

/// Rasteriza puntos a una grilla de `cell_size` mediante TIN. Devuelve además
/// cuántos puntos repetían la ubicación de otro: queda la última cota.
pub fn rasterize(
    points: &[TopoPoint],
    crs: Crs,
    cell_size: f64,
    max_edge: Option<f64>,
) -> HsResult<(Raster, usize)> {
    if !(cell_size > 0.0 && cell_size.is_finite()) {
        return Err(HsError::InvalidInput(format!(
            "tamaño de celda inválido: {cell_size}"
        )));
    }
    // Coordenadas relativas al mínimo para conservar precisión en la triangulación.
    let x0 = points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let y0 = points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let x1 = points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let y1 = points.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);

    let mut tri: DelaunayTriangulation<V> = DelaunayTriangulation::new();
    let mut dup = 0usize;
    for p in points {
        let before = tri.num_vertices();
        tri.insert(V {
            p: Point2::new(p.x - x0, p.y - y0),
            z: p.z,
        })
        .map_err(|e| HsError::InvalidInput(format!("punto inválido para TIN: {e:?}")))?;
        if tri.num_vertices() == before {
            dup += 1;
        }
    }
    if tri.num_inner_faces() == 0 {
        return Err(HsError::InvalidInput(
            "los puntos son colineales: no forman superficie".into(),
        ));
    }

    let width = ((x1 - x0) / cell_size).ceil().max(1.0) as usize;
    let height = ((y1 - y0) / cell_size).ceil().max(1.0) as usize;
    if width.saturating_mul(height) > 400_000_000 {
        return Err(HsError::InvalidInput(format!(
            "grilla demasiado grande: {width}×{height}"
        )));
    }
    let geo = GeoTransform::north_up(x0, y0 + height as f64 * cell_size, cell_size);
    let max_edge2 = max_edge.map(|m| m * m);

    let rows: Vec<Vec<f32>> = (0..height)
        .into_par_iter()
        .map(|row| {
            let mut out = vec![f32::NAN; width];
            for (col, cell) in out.iter_mut().enumerate() {
                let (x, y) = geo.pixel_center(col as f64, row as f64);
                let q = Point2::new(x - x0, y - y0);
                if let Some(z) = interpolate(&tri, q, max_edge2) {
                    *cell = z as f32;
                }
            }
            out
        })
        .collect();
    let data = rows.concat();
    if data.iter().all(|z| z.is_nan()) {
        return Err(HsError::InvalidInput(
            "ninguna celda queda entre los puntos: revisá la celda y la arista máxima".into(),
        ));
    }
    Ok((Raster::new(width, height, geo, Some(crs), data)?, dup))
}

fn interpolate(
    tri: &DelaunayTriangulation<V>,
    q: Point2<f64>,
    max_edge2: Option<f64>,
) -> Option<f64> {
    use spade::PositionInTriangulation::*;
    let face = match tri.locate(q) {
        OnFace(f) => tri.face(f),
        OnVertex(v) => return Some(tri.vertex(v).data().z),
        OnEdge(e) => {
            let e = tri.directed_edge(e);
            e.face().as_inner().or_else(|| e.rev().face().as_inner())?
        }
        OutsideOfConvexHull(_) | NoTriangulation => return None,
    };
    let [a, b, c] = face.vertices().map(|v| *v.data());
    if let Some(m2) = max_edge2 {
        let d2 = |u: V, v: V| (u.p.x - v.p.x).powi(2) + (u.p.y - v.p.y).powi(2);
        if d2(a, b) > m2 || d2(b, c) > m2 || d2(c, a) > m2 {
            return None;
        }
    }
    // Coordenadas baricéntricas.
    let det = (b.p.y - c.p.y) * (a.p.x - c.p.x) + (c.p.x - b.p.x) * (a.p.y - c.p.y);
    if det.abs() < f64::EPSILON {
        return None;
    }
    let l1 = ((b.p.y - c.p.y) * (q.x - c.p.x) + (c.p.x - b.p.x) * (q.y - c.p.y)) / det;
    let l2 = ((c.p.y - a.p.y) * (q.x - c.p.x) + (a.p.x - c.p.x) * (q.y - c.p.y)) / det;
    let l3 = 1.0 - l1 - l2;
    Some(l1 * a.z + l2 * b.z + l3 * c.z)
}
