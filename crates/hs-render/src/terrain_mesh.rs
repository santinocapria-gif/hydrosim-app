//! Terreno para la vista 3D, derivado de un raster.
//!
//! Es una **representación gráfica**: de lejos se dibuja con menos detalle que
//! el DEM. Nunca se usa para el cálculo hidráulico.

use glam::Vec3;
use hs_gis::Raster;
use std::sync::Arc;

/// Origen de las coordenadas locales: caben en `f32` sin perder milímetros.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LocalFrame {
    pub origin_xy: (f64, f64),
    pub z_ref: f64,
}

impl LocalFrame {
    pub fn local(&self, p: [f64; 2], z: f64) -> [f32; 3] {
        [
            (p[0] - self.origin_xy.0) as f32,
            (p[1] - self.origin_xy.1) as f32,
            (z - self.z_ref) as f32,
        ]
    }
}

pub struct TerrainMesh {
    raster: Arc<Raster>,
    /// Paso de submuestreo (1 = todas las celdas).
    pub step: usize,
    /// Puntos por lado.
    pub size: [usize; 2],
    /// Separación entre puntos hacia el este y hacia el sur (m).
    pub cell: [f32; 2],
    /// Primer punto (noroeste) en coordenadas locales.
    pub corner: [f32; 2],
    /// Centro (coordenadas del CRS) que corresponde al origen local.
    pub origin_xy: (f64, f64),
    pub z_ref: f64,
    pub z_range: f64,
    /// Extensión horizontal máxima [m].
    pub extent: f32,
}

impl TerrainMesh {
    /// Usa todas las celdas mientras no haya más de `max_side` por lado.
    pub fn from_raster(r: &Arc<Raster>, max_side: usize) -> Self {
        let step = r.width.max(r.height).div_ceil(max_side.max(2)).max(1);
        let s = r.stats();
        let (z_ref, z_range) = if s.valid > 0 {
            (s.min, (s.max - s.min).max(1e-3))
        } else {
            (0.0, 1.0)
        };
        let (xmin, ymin, xmax, ymax) = r.bounds();
        let origin = ((xmin + xmax) * 0.5, (ymin + ymax) * 0.5);
        let (x, y) = r.geo.pixel_center(0.0, 0.0);
        Self {
            raster: r.clone(),
            step,
            size: [r.width.div_ceil(step), r.height.div_ceil(step)],
            cell: [r.geo.dx, -r.geo.dy].map(|d| (d * step as f64) as f32),
            corner: [(x - origin.0) as f32, (y - origin.1) as f32],
            origin_xy: origin,
            z_ref,
            z_range,
            extent: (xmax - xmin).max(ymax - ymin) as f32,
        }
    }

    pub fn frame(&self) -> LocalFrame {
        LocalFrame {
            origin_xy: self.origin_xy,
            z_ref: self.z_ref,
        }
    }

    /// Cota local de un punto; `NaN` sin dato.
    pub fn z(&self, i: usize, j: usize) -> f32 {
        let z = self.raster.data[j * self.step * self.raster.width + i * self.step];
        (z as f64 - self.z_ref) as f32
    }

    /// Intersección de un rayo (en coordenadas locales con exageración) con la
    /// superficie. Devuelve el punto local sin exageración.
    pub fn pick(&self, origin: Vec3, dir: Vec3, exaggeration: f32) -> Option<Vec3> {
        let height = |x: f32, y: f32| -> Option<f32> {
            let fi = ((x - self.corner[0]) / self.cell[0]).round();
            let fj = ((self.corner[1] - y) / self.cell[1]).round();
            let inside = |f: f32, n: usize| f >= 0.0 && f < n as f32;
            if !inside(fi, self.size[0]) || !inside(fj, self.size[1]) {
                return None;
            }
            let z = self.z(fi as usize, fj as usize);
            (!z.is_nan()).then_some(z * exaggeration)
        };
        // Sólo importa el tramo entre la cota más alta y la más baja.
        let dt = self.cell[0].min(self.cell[1]) * 0.25;
        let far = self.extent * 6.0 + origin.length();
        let at = |z: f32| (z - origin.z) / dir.z;
        let (from, to) = if dir.z < 0.0 {
            (
                at(self.z_range as f32 * exaggeration).max(0.0),
                at(0.0).min(far),
            )
        } else {
            (0.0, far)
        };
        let mut above = true;
        for k in 0..=((to - from + 2.0 * dt) / dt).max(0.0) as usize {
            let p = origin + dir * (from + k as f32 * dt);
            if let Some(h) = height(p.x, p.y) {
                let now = p.z > h;
                if !now && above {
                    return Some(Vec3::new(p.x, p.y, h / exaggeration));
                }
                above = now;
            }
        }
        None
    }

    /// Convierte un punto local a coordenadas del CRS y cota absoluta.
    pub fn to_world(&self, p: Vec3) -> (f64, f64, f64) {
        (
            p.x as f64 + self.origin_xy.0,
            p.y as f64 + self.origin_xy.1,
            p.z as f64 + self.z_ref,
        )
    }
}
