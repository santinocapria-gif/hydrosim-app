//! Peligrosidad y elementos alcanzados por el agua.

use hs_core::HsResult;
use hs_gis::Raster;
use hs_model::vector::{Geometry, Vertex};
use hs_simulation::{Field, Run};
use hs_vector::algo::{closest_on_segment, dist, point_in_ring};

/// Clases de peligrosidad de la guía australiana 7-3 (AIDR, 2017), basada en
/// Smith, Davey y Cox (2014).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hazard {
    H1,
    H2,
    H3,
    H4,
    H5,
    H6,
}

impl Hazard {
    pub const ALL: [Self; 6] = [Self::H1, Self::H2, Self::H3, Self::H4, Self::H5, Self::H6];

    /// Con el tirante (m), la velocidad (m/s) y el producto (m²/s) máximos.
    /// Como pueden no ser simultáneos, el resultado queda del lado seguro.
    pub fn of(depth: f64, speed: f64, product: f64) -> Self {
        // Límites de tirante × velocidad, tirante y velocidad.
        for (class, dv, d, v) in [
            (Self::H1, 0.3, 0.3, 2.0),
            (Self::H2, 0.6, 0.5, 2.0),
            (Self::H3, 0.6, 1.2, 2.0),
            (Self::H4, 1.0, 2.0, 2.0),
            (Self::H5, 4.0, 4.0, 4.0),
        ] {
            if product <= dv && depth <= d && speed <= v {
                return class;
            }
        }
        Self::H6
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::H1 => "H1",
            Self::H2 => "H2",
            Self::H3 => "H3",
            Self::H4 => "H4",
            Self::H5 => "H5",
            Self::H6 => "H6",
        }
    }

    pub fn meaning(self) -> &'static str {
        match self {
            Self::H1 => "Sin restricciones para personas, vehículos ni edificios",
            Self::H2 => "Peligroso para vehículos chicos",
            Self::H3 => "Peligroso para vehículos, chicos y personas mayores",
            Self::H4 => "Peligroso para personas y vehículos",
            Self::H5 => "Daño estructural posible en edificios",
            Self::H6 => "Colapso posible de cualquier edificio",
        }
    }
}

/// Clase por celda; `None` seca (menos de `min` de agua) o fuera del dominio.
pub fn hazard_map(run: &Run, min: f64) -> HsResult<(Raster, Vec<Option<Hazard>>)> {
    let depth = run.load(Field::MaxDepth)?;
    let speed = run.load(Field::MaxSpeed)?;
    let product = run.load(Field::MaxDepthSpeed)?;
    let class = depth
        .data
        .iter()
        .zip(&speed.data)
        .zip(&product.data)
        .map(|((h, v), p)| (*h as f64 >= min).then(|| Hazard::of(*h as f64, *v as f64, *p as f64)))
        .collect();
    Ok((depth, class))
}

/// Edificio con agua contra sus paredes.
#[derive(Debug, Clone, PartialEq)]
pub struct Affected {
    /// Posición en la lista de edificios.
    pub index: usize,
    /// Tirante máximo en las celdas que lo rodean (m).
    pub depth: f64,
    pub hazard: Hazard,
    /// Primera vez que hay 5 cm de agua (s); `None` si no llega a tanto.
    pub arrival: Option<f64>,
    /// Centro aproximado.
    pub at: [f64; 2],
}

fn rings(g: &Geometry) -> Vec<&[Vertex]> {
    match g {
        Geometry::Polygon { exterior, holes } => std::iter::once(exterior.as_slice())
            .chain(holes.iter().map(Vec::as_slice))
            .collect(),
        _ => vec![],
    }
}

/// Edificios con al menos `min` de agua en una celda libre a menos de una
/// celda y media de sus paredes, del más al menos comprometido. No dice nada
/// del interior: el modelo no deja entrar agua a los edificios.
pub fn affected_buildings(run: &Run, buildings: &[Geometry], min: f64) -> HsResult<Vec<Affected>> {
    let (depth, class) = hazard_map(run, min)?;
    let arrival = run.load(Field::Arrival)?;
    let reach = 1.5 * depth.cell_size();
    let mut out = Vec::new();
    for (index, b) in buildings.iter().enumerate() {
        let rings = rings(b);
        let Some(outer) = rings.first().filter(|r| r.len() >= 3) else {
            continue;
        };
        let fold = |k: usize, f: fn(f64, f64) -> f64, s: f64| outer.iter().map(|v| v[k]).fold(s, f);
        let (x0, x1) = (
            fold(0, f64::min, f64::INFINITY),
            fold(0, f64::max, f64::NEG_INFINITY),
        );
        let (y0, y1) = (
            fold(1, f64::min, f64::INFINITY),
            fold(1, f64::max, f64::NEG_INFINITY),
        );
        let (c0, r0) = depth.geo.world_to_pixel(x0 - reach, y1 + reach);
        let (c1, r1) = depth.geo.world_to_pixel(x1 + reach, y0 - reach);
        let span = |a: f64, b: f64, n: usize| {
            (a.floor().max(0.0) as usize)..((b.ceil().max(0.0) as usize).min(n))
        };
        let mut found: Option<Affected> = None;
        for r in span(r0, r1, depth.height) {
            for c in span(c0, c1, depth.width) {
                let k = r * depth.width + c;
                let Some(hazard) = class[k] else { continue };
                let (x, y) = depth.geo.pixel_center(c as f64, r as f64);
                let near = rings.iter().any(|g| {
                    (0..g.len()).any(|i| {
                        let (a, b) = (g[i], g[(i + 1) % g.len()]);
                        dist(closest_on_segment([x, y], a, b).0, [x, y]) <= reach
                    })
                });
                if !near && !point_in_ring([x, y], outer) {
                    continue;
                }
                let e = found.get_or_insert(Affected {
                    index,
                    depth: 0.0,
                    hazard,
                    arrival: None,
                    at: [0.5 * (x0 + x1), 0.5 * (y0 + y1)],
                });
                e.depth = e.depth.max(depth.data[k] as f64);
                e.hazard = e.hazard.max(hazard);
                let t = Some(arrival.data[k] as f64).filter(|t| t.is_finite());
                e.arrival = [e.arrival, t].into_iter().flatten().reduce(f64::min);
            }
        }
        out.extend(found);
    }
    out.sort_by(|a, b| b.depth.total_cmp(&a.depth));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_follow_the_guide() {
        assert_eq!(Hazard::of(0.2, 1.0, 0.2), Hazard::H1);
        // Poca agua pero rápida.
        assert_eq!(Hazard::of(0.2, 1.9, 0.38), Hazard::H2);
        assert_eq!(Hazard::of(1.0, 0.1, 0.1), Hazard::H3);
        assert_eq!(Hazard::of(1.5, 0.6, 0.9), Hazard::H4);
        assert_eq!(Hazard::of(0.1, 2.5, 0.25), Hazard::H5);
        assert_eq!(Hazard::of(2.0, 3.0, 6.0), Hazard::H6);
        assert_eq!(Hazard::of(5.0, 0.0, 0.0), Hazard::H6);
    }
}
