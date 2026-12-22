//! Malla de visualización derivada de un raster de terreno.
//!
//! Es una **representación gráfica**: puede estar submuestreada respecto del
//! DEM. Nunca se usa para el cálculo hidráulico.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use hs_gis::Raster;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct TerrainVertex {
    /// x, y relativos al centro del raster [m]; z relativa a `z_ref` [m].
    pub pos: [f32; 3],
    /// Gradiente (dz/dx, dz/dy) sin exagerar.
    pub grad: [f32; 2],
}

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
    pub vertices: Vec<TerrainVertex>,
    pub indices: Vec<u32>,
    /// Paso de submuestreo (1 = resolución completa).
    pub step: usize,
    /// Centro (coordenadas del CRS) que corresponde al origen local.
    pub origin_xy: (f64, f64),
    pub z_ref: f64,
    pub z_range: f64,
    /// Extensión horizontal máxima [m].
    pub extent: f32,
    // copia submuestreada para consulta de cotas (rayo)
    grid_w: usize,
    grid_h: usize,
    cell: f32,
    zs: Vec<f32>,
}

impl TerrainMesh {
    /// Construye la malla limitando a `max_side` vértices por lado.
    pub fn from_raster(r: &Raster, max_side: usize) -> Self {
        let step = r.width.max(r.height).div_ceil(max_side.max(2)).max(1);
        let gw = r.width.div_ceil(step);
        let gh = r.height.div_ceil(step);
        let s = r.stats();
        let (z_ref, z_range) = if s.valid > 0 {
            (s.min, (s.max - s.min).max(1e-3))
        } else {
            (0.0, 1.0)
        };
        let (xmin, ymin, xmax, ymax) = r.bounds();
        let origin = ((xmin + xmax) * 0.5, (ymin + ymax) * 0.5);
        let cell = (r.cell_size() * step as f64) as f32;

        let mut zs = vec![f32::NAN; gw * gh];
        for j in 0..gh {
            for i in 0..gw {
                if let Some(z) = r.get((i * step).min(r.width - 1), (j * step).min(r.height - 1)) {
                    zs[j * gw + i] = (z as f64 - z_ref) as f32;
                }
            }
        }
        let at = |i: isize, j: isize| -> f32 {
            let i = i.clamp(0, gw as isize - 1) as usize;
            let j = j.clamp(0, gh as isize - 1) as usize;
            zs[j * gw + i]
        };
        let mut vertices = Vec::with_capacity(gw * gh);
        for j in 0..gh {
            for i in 0..gw {
                let (x, y) = r.geo.pixel_center((i * step) as f64, (j * step) as f64);
                let z = zs[j * gw + i];
                let (ii, jj) = (i as isize, j as isize);
                let c = |v: f32| if v.is_nan() { z } else { v };
                // filas crecen hacia el sur: dz/dy = (norte - sur)
                let dzdx = (c(at(ii + 1, jj)) - c(at(ii - 1, jj))) / (2.0 * cell);
                let dzdy = (c(at(ii, jj - 1)) - c(at(ii, jj + 1))) / (2.0 * cell);
                vertices.push(TerrainVertex {
                    pos: [
                        (x - origin.0) as f32,
                        (y - origin.1) as f32,
                        if z.is_nan() { 0.0 } else { z },
                    ],
                    grad: [
                        if dzdx.is_nan() { 0.0 } else { dzdx },
                        if dzdy.is_nan() { 0.0 } else { dzdy },
                    ],
                });
            }
        }
        let mut indices = Vec::with_capacity((gw - 1) * (gh - 1) * 6);
        for j in 0..gh.saturating_sub(1) {
            for i in 0..gw.saturating_sub(1) {
                let a = (j * gw + i) as u32;
                let b = a + 1;
                let c = a + gw as u32;
                let d = c + 1;
                // No se dibujan triángulos con algún vértice NoData.
                let ok = |k: u32| !zs[k as usize].is_nan();
                if ok(a) && ok(c) && ok(b) {
                    indices.extend_from_slice(&[a, c, b]);
                }
                if ok(b) && ok(c) && ok(d) {
                    indices.extend_from_slice(&[b, c, d]);
                }
            }
        }
        Self {
            vertices,
            indices,
            step,
            origin_xy: origin,
            z_ref,
            z_range,
            extent: (xmax - xmin).max(ymax - ymin) as f32,
            grid_w: gw,
            grid_h: gh,
            cell,
            zs,
        }
    }

    pub fn frame(&self) -> LocalFrame {
        LocalFrame {
            origin_xy: self.origin_xy,
            z_ref: self.z_ref,
        }
    }

    /// Intersección de un rayo (en coordenadas locales con exageración) con la
    /// superficie. Devuelve el punto local sin exageración.
    pub fn pick(&self, origin: Vec3, dir: Vec3, exaggeration: f32) -> Option<Vec3> {
        let [x00, y00, _] = self.vertices[0].pos;
        let height = |x: f32, y: f32| -> Option<f32> {
            let fi = (x - x00) / self.cell;
            let fj = (y00 - y) / self.cell;
            if fi < 0.0
                || fj < 0.0
                || fi > (self.grid_w - 1) as f32
                || fj > (self.grid_h - 1) as f32
            {
                return None;
            }
            let z = self.zs[fj.round() as usize * self.grid_w + fi.round() as usize];
            (!z.is_nan()).then_some(z * exaggeration)
        };
        let dt = self.cell * 0.25;
        let max_t = self.extent * 6.0 + origin.length();
        let mut t = 0.0;
        let mut prev_above = true;
        while t < max_t {
            let p = origin + dir * t;
            if let Some(h) = height(p.x, p.y) {
                let above = p.z > h;
                if !above && prev_above {
                    return Some(Vec3::new(p.x, p.y, h / exaggeration));
                }
                prev_above = above;
            }
            t += dt;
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
