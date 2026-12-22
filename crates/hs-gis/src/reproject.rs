//! Reproyección de rasters de terreno.
//!
//! Implementación propia (no `GDALReprojectImage`) para controlar
//! explícitamente el tratamiento de NoData: una celda de salida es NoData si
//! cualquiera de los 4 vecinos de origen lo es. No se extrapolan cotas.

use crate::crs::{transform, transformer};
use crate::{Crs, GeoTransform, Raster, gerr};
use hs_core::{HsError, HsResult};

/// Reproyecta `src` a `dst_crs` con interpolación bilineal.
///
/// `cell_size`: tamaño de celda de salida en unidades del CRS destino. Si es
/// `None`, se estima conservando aproximadamente el número de celdas.
pub fn reproject(src: &Raster, dst_crs: &Crs, cell_size: Option<f64>) -> HsResult<Raster> {
    let src_crs = src
        .crs
        .as_ref()
        .ok_or_else(|| HsError::InvalidInput("el raster de origen no tiene CRS".into()))?;
    if src.geo.is_rotated() {
        return Err(HsError::InvalidInput("raster rotado no soportado".into()));
    }

    // 1. Contorno del origen muestreado densamente → extensión en destino.
    let n = 64usize;
    let (xmin, ymin, xmax, ymax) = src.bounds();
    let mut xs = Vec::with_capacity(4 * n);
    let mut ys = Vec::with_capacity(4 * n);
    for i in 0..n {
        let t = i as f64 / (n - 1) as f64;
        for (x, y) in [
            (xmin + t * (xmax - xmin), ymin),
            (xmin + t * (xmax - xmin), ymax),
            (xmin, ymin + t * (ymax - ymin)),
            (xmax, ymin + t * (ymax - ymin)),
        ] {
            xs.push(x);
            ys.push(y);
        }
    }
    transform(src_crs, dst_crs, &mut xs, &mut ys)?;
    let fold = |v: &[f64], f: fn(f64, f64) -> f64, init: f64| v.iter().copied().fold(init, f);
    let (dxmin, dxmax) = (
        fold(&xs, f64::min, f64::INFINITY),
        fold(&xs, f64::max, f64::NEG_INFINITY),
    );
    let (dymin, dymax) = (
        fold(&ys, f64::min, f64::INFINITY),
        fold(&ys, f64::max, f64::NEG_INFINITY),
    );
    if !(dxmin.is_finite() && dxmax.is_finite() && dymin.is_finite() && dymax.is_finite()) {
        return Err(HsError::InvalidInput(
            "la extensión no se pudo transformar".into(),
        ));
    }

    let cell = match cell_size {
        Some(c) if c > 0.0 && c.is_finite() => c,
        Some(c) => {
            return Err(HsError::InvalidInput(format!(
                "tamaño de celda inválido: {c}"
            )));
        }
        None => (((dxmax - dxmin) * (dymax - dymin)) / (src.width * src.height) as f64).sqrt(),
    };
    let width = ((dxmax - dxmin) / cell).ceil().max(1.0) as usize;
    let height = ((dymax - dymin) / cell).ceil().max(1.0) as usize;
    if width.saturating_mul(height) > 400_000_000 {
        return Err(HsError::InvalidInput(format!(
            "raster de salida demasiado grande: {width}×{height}"
        )));
    }
    let geo = GeoTransform::north_up(dxmin, dymax, cell);

    // 2. Para cada celda destino: centro → CRS origen → muestreo bilineal.
    let mut data = vec![f32::NAN; width * height];
    let back = transformer(dst_crs, src_crs)?;
    let mut zs = vec![0.0; width];
    let mut bx = Vec::with_capacity(width);
    let mut by = Vec::with_capacity(width);
    for row in 0..height {
        bx.clear();
        by.clear();
        for col in 0..width {
            let (x, y) = geo.pixel_center(col as f64, row as f64);
            bx.push(x);
            by.push(y);
        }
        zs.fill(0.0);
        back.transform_coords(&mut bx, &mut by, &mut zs)
            .map_err(gerr)?;
        for col in 0..width {
            if let Some(z) = src.sample_bilinear(bx[col], by[col]) {
                data[row * width + col] = z as f32;
            }
        }
    }
    Raster::new(width, height, geo, Some(dst_crs.clone()), data)
}
