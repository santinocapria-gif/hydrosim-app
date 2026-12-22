//! Rasters de una banda (DEM) en memoria.
//!
//! Convención interna: los valores sin dato se representan como `NaN`.
//! Al leer, el valor NoData del archivo se convierte a `NaN`; al escribir,
//! `NaN` se escribe como [`NODATA_OUT`] y se declara como NoData.

use crate::{Crs, CrsKind, gerr};
use gdal::raster::Buffer;
use gdal::{Dataset, DriverManager};
use hs_core::{HsError, HsResult};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Valor NoData usado al escribir GeoTIFF.
pub const NODATA_OUT: f64 = -9999.0;

/// Transformación afín píxel→mundo (convención GDAL).
/// `x = x0 + col*dx + row*rx`, `y = y0 + col*ry + row*dy` (bordes de píxel).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GeoTransform {
    pub x0: f64,
    pub dx: f64,
    pub rx: f64,
    pub y0: f64,
    pub ry: f64,
    pub dy: f64,
}

impl GeoTransform {
    pub fn north_up(x0: f64, y0: f64, cell: f64) -> Self {
        Self {
            x0,
            dx: cell,
            rx: 0.0,
            y0,
            ry: 0.0,
            dy: -cell,
        }
    }

    pub fn from_gdal(g: [f64; 6]) -> Self {
        Self {
            x0: g[0],
            dx: g[1],
            rx: g[2],
            y0: g[3],
            ry: g[4],
            dy: g[5],
        }
    }

    pub fn to_gdal(self) -> [f64; 6] {
        [self.x0, self.dx, self.rx, self.y0, self.ry, self.dy]
    }

    pub fn is_rotated(&self) -> bool {
        self.rx != 0.0 || self.ry != 0.0
    }

    /// Centro del píxel (col, row) en coordenadas de mundo.
    pub fn pixel_center(&self, col: f64, row: f64) -> (f64, f64) {
        let (c, r) = (col + 0.5, row + 0.5);
        (
            self.x0 + c * self.dx + r * self.rx,
            self.y0 + c * self.ry + r * self.dy,
        )
    }

    /// Coordenadas continuas de píxel (borde = entero) para un punto de mundo.
    /// Sólo para transformaciones sin rotación.
    pub fn world_to_pixel(&self, x: f64, y: f64) -> (f64, f64) {
        debug_assert!(!self.is_rotated());
        ((x - self.x0) / self.dx, (y - self.y0) / self.dy)
    }
}

/// Advertencias de calidad de un raster de terreno. No bloquean la
/// importación; se muestran al usuario y quedan en el registro.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RasterWarning {
    /// El archivo no declara CRS: el usuario debe elegirlo.
    MissingCrs,
    /// CRS geográfico (grados): no apto para cálculo hidráulico sin reproyectar.
    GeographicCrs,
    /// Unidades lineales distintas de metros.
    NonMetricUnits { unit: String, meters_per_unit: f64 },
    /// Transformación rotada/cizallada: no soportada para el cálculo.
    RotatedGeoTransform,
    /// Píxeles no cuadrados.
    NonSquarePixels { dx: f64, dy: f64 },
    /// El archivo no declara NoData (valores extremos podrían ser vacíos).
    NoDataUndeclared,
    /// Porcentaje alto de celdas sin dato.
    ManyNoData { percent: f64 },
    /// Cotas fuera de un rango plausible en la Tierra (posible error de unidades).
    ImplausibleElevations { min: f64, max: f64 },
}

impl std::fmt::Display for RasterWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingCrs => write!(
                f,
                "El archivo no declara sistema de coordenadas; elegilo manualmente."
            ),
            Self::GeographicCrs => write!(
                f,
                "CRS geográfico (grados): reproyectá a un sistema proyectado en metros antes de calcular."
            ),
            Self::NonMetricUnits {
                unit,
                meters_per_unit,
            } => write!(
                f,
                "Unidades lineales '{unit}' ({meters_per_unit} m/unidad), no metros."
            ),
            Self::RotatedGeoTransform => write!(
                f,
                "Raster rotado: no soportado para cálculo; reproyectá/remuestreá."
            ),
            Self::NonSquarePixels { dx, dy } => write!(f, "Píxeles no cuadrados ({dx} × {dy})."),
            Self::NoDataUndeclared => write!(f, "El archivo no declara valor NoData."),
            Self::ManyNoData { percent } => write!(f, "{percent:.1} % de celdas sin dato."),
            Self::ImplausibleElevations { min, max } => write!(
                f,
                "Cotas fuera de rango plausible ({min:.2} a {max:.2}); ¿unidades o NoData incorrectos?"
            ),
        }
    }
}

/// Raster de una banda en memoria, valores `f32`, NoData = `NaN`.
#[derive(Debug, Clone, PartialEq)]
pub struct Raster {
    pub width: usize,
    pub height: usize,
    pub geo: GeoTransform,
    pub crs: Option<Crs>,
    /// Fila mayor (row-major), `width * height` valores.
    pub data: Vec<f32>,
}

/// Sombreado de relieve (Horn 1981), azimut 315°, altura 45°. Devuelve 0..1.
/// `NaN` en vecinos se trata replicando el valor central.
pub fn hillshade(z: [[f32; 3]; 3], cell: f64, exaggeration: f64) -> f32 {
    let c = z[1][1];
    let g = |v: f32| if v.is_nan() { c } else { v } as f64;
    let (a, b, cc) = (g(z[0][0]), g(z[0][1]), g(z[0][2]));
    let (d, f) = (g(z[1][0]), g(z[1][2]));
    let (gg, h, i) = (g(z[2][0]), g(z[2][1]), g(z[2][2]));
    let dzdx = ((cc + 2.0 * f + i) - (a + 2.0 * d + gg)) / (8.0 * cell) * exaggeration;
    let dzdy = ((gg + 2.0 * h + i) - (a + 2.0 * b + cc)) / (8.0 * cell) * exaggeration;
    let slope = (dzdx * dzdx + dzdy * dzdy).sqrt().atan();
    let aspect = dzdy.atan2(-dzdx);
    let zen = (90f64 - 45.0).to_radians();
    let az = (360.0 - 315.0 + 90.0f64).to_radians();
    let v = zen.cos() * slope.cos() + zen.sin() * slope.sin() * (az - aspect).cos();
    v.clamp(0.0, 1.0) as f32
}

/// Estadísticas básicas de los valores válidos.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RasterStats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub valid: usize,
    pub nodata: usize,
}

impl Raster {
    pub fn new(
        width: usize,
        height: usize,
        geo: GeoTransform,
        crs: Option<Crs>,
        data: Vec<f32>,
    ) -> HsResult<Self> {
        if width == 0 || height == 0 || data.len() != width * height {
            return Err(HsError::InvalidInput(format!(
                "dimensiones inválidas: {width}×{height} con {} valores",
                data.len()
            )));
        }
        Ok(Self {
            width,
            height,
            geo,
            crs,
            data,
        })
    }

    /// Ordena las filas de norte a sur y las columnas de oeste a este, si venían
    /// al revés (grillas XYZ, por ejemplo): el resto del programa lo supone.
    fn north_up(mut self) -> Self {
        if self.geo.is_rotated() {
            return self;
        }
        if self.geo.dy > 0.0 {
            self.geo.y0 += self.height as f64 * self.geo.dy;
            self.geo.dy = -self.geo.dy;
            let rows: Vec<&[f32]> = self.data.rchunks_exact(self.width).collect();
            self.data = rows.concat();
        }
        if self.geo.dx < 0.0 {
            self.geo.x0 += self.width as f64 * self.geo.dx;
            self.geo.dx = -self.geo.dx;
            self.data
                .chunks_exact_mut(self.width)
                .for_each(<[f32]>::reverse);
        }
        self
    }

    #[inline]
    pub fn get(&self, col: usize, row: usize) -> Option<f32> {
        // Sin esto, una columna de más caería en la fila siguiente.
        if col >= self.width {
            return None;
        }
        let v = *self.data.get(row * self.width + col)?;
        (!v.is_nan()).then_some(v)
    }

    /// Tamaño de celda (sólo rasters sin rotación y de píxel cuadrado).
    pub fn cell_size(&self) -> f64 {
        self.geo.dx.abs()
    }

    /// (xmin, ymin, xmax, ymax) del raster (sin rotación).
    pub fn bounds(&self) -> (f64, f64, f64, f64) {
        let xa = self.geo.x0;
        let xb = self.geo.x0 + self.width as f64 * self.geo.dx;
        let ya = self.geo.y0;
        let yb = self.geo.y0 + self.height as f64 * self.geo.dy;
        (xa.min(xb), ya.min(yb), xa.max(xb), ya.max(yb))
    }

    pub fn stats(&self) -> RasterStats {
        let (mut min, mut max, mut sum, mut n) = (f64::INFINITY, f64::NEG_INFINITY, 0.0, 0usize);
        for &v in &self.data {
            if !v.is_nan() {
                let v = v as f64;
                min = min.min(v);
                max = max.max(v);
                sum += v;
                n += 1;
            }
        }
        RasterStats {
            min,
            max,
            mean: if n > 0 { sum / n as f64 } else { f64::NAN },
            valid: n,
            nodata: self.data.len() - n,
        }
    }

    /// Interpolación bilineal en coordenadas de mundo. `None` si el punto cae
    /// fuera o si alguno de los 4 vecinos es NoData (no se inventan cotas).
    pub fn sample_bilinear(&self, x: f64, y: f64) -> Option<f64> {
        let (px, py) = self.geo.world_to_pixel(x, y);
        // centros de píxel en (i+0.5)
        let fx = px - 0.5;
        let fy = py - 0.5;
        if fx < -0.5 || fy < -0.5 || fx > self.width as f64 - 0.5 || fy > self.height as f64 - 0.5 {
            return None;
        }
        let c0 = fx.floor().clamp(0.0, (self.width - 1) as f64) as usize;
        let r0 = fy.floor().clamp(0.0, (self.height - 1) as f64) as usize;
        let c1 = (c0 + 1).min(self.width - 1);
        let r1 = (r0 + 1).min(self.height - 1);
        let tx = (fx - c0 as f64).clamp(0.0, 1.0);
        let ty = (fy - r0 as f64).clamp(0.0, 1.0);
        let v00 = self.get(c0, r0)? as f64;
        let v10 = self.get(c1, r0)? as f64;
        let v01 = self.get(c0, r1)? as f64;
        let v11 = self.get(c1, r1)? as f64;
        Some(
            v00 * (1.0 - tx) * (1.0 - ty)
                + v10 * tx * (1.0 - ty)
                + v01 * (1.0 - tx) * ty
                + v11 * tx * ty,
        )
    }

    /// Diagnóstico de calidad del raster como terreno.
    pub fn diagnose(&self, nodata_declared: bool) -> Vec<RasterWarning> {
        let mut w = Vec::new();
        match &self.crs {
            None => w.push(RasterWarning::MissingCrs),
            Some(c) if c.kind == CrsKind::Geographic => w.push(RasterWarning::GeographicCrs),
            Some(c) if c.kind == CrsKind::Projected && (c.meters_per_unit - 1.0).abs() > 1e-9 => w
                .push(RasterWarning::NonMetricUnits {
                    unit: c.unit_name.clone(),
                    meters_per_unit: c.meters_per_unit,
                }),
            _ => {}
        }
        if self.geo.is_rotated() {
            w.push(RasterWarning::RotatedGeoTransform);
        }
        if ((self.geo.dx.abs() - self.geo.dy.abs()) / self.geo.dx.abs()).abs() > 1e-6 {
            w.push(RasterWarning::NonSquarePixels {
                dx: self.geo.dx,
                dy: self.geo.dy,
            });
        }
        if !nodata_declared {
            w.push(RasterWarning::NoDataUndeclared);
        }
        let s = self.stats();
        let pct = 100.0 * s.nodata as f64 / self.data.len() as f64;
        if pct > 20.0 {
            w.push(RasterWarning::ManyNoData { percent: pct });
        }
        // Mar Muerto ≈ -430 m; Everest ≈ 8849 m.
        if s.valid > 0 && (s.min < -450.0 || s.max > 9000.0) {
            w.push(RasterWarning::ImplausibleElevations {
                min: s.min,
                max: s.max,
            });
        }
        w
    }
}

/// Lee la banda 1 de un raster (GeoTIFF, ASCII grid, XYZ regular, …).
/// Devuelve el raster y si el archivo declaraba NoData.
pub fn read_raster(path: &Path) -> HsResult<(Raster, bool)> {
    crate::init();
    let ds = Dataset::open(path).map_err(gerr)?;
    let (w, h) = ds.raster_size();
    if ds.raster_count() < 1 {
        return Err(HsError::InvalidInput("el raster no tiene bandas".into()));
    }
    let geo = GeoTransform::from_gdal(ds.geo_transform().map_err(gerr)?);
    let crs = match ds.spatial_ref() {
        Ok(sr) => Some(Crs::from_spatial_ref(&sr)?),
        Err(_) => None,
    };
    let band = ds.rasterband(1).map_err(gerr)?;
    let nodata = band.no_data_value();
    let empty = nodata.map(|n| n as f32);
    // Algunos DEM guardan enteros con escala: cotas en centímetros, por ejemplo.
    let (scale, offset) = (band.scale().unwrap_or(1.0), band.offset().unwrap_or(0.0));
    let buf: Buffer<f32> = band
        .read_as::<f32>((0, 0), (w, h), (w, h), None)
        .map_err(gerr)?;
    let mut data = buf.into_shape_and_vec().1;
    for v in &mut data {
        if empty == Some(*v) || !v.is_finite() {
            *v = f32::NAN;
        } else if (scale, offset) != (1.0, 0.0) {
            *v = (f64::from(*v) * scale + offset) as f32;
        }
    }
    let r = Raster::new(w, h, geo, crs, data)?.north_up();
    tracing::debug!(path = %path.display(), w, h, "raster leído");
    Ok((r, nodata.is_some()))
}

/// Valor de la celda que contiene el punto, leyendo sólo su bloque. `NaN` si
/// no tiene dato, `None` si el punto cae fuera.
pub fn read_value(path: &Path, p: [f64; 2]) -> HsResult<Option<f32>> {
    crate::init();
    let ds = Dataset::open(path).map_err(gerr)?;
    let (w, h) = ds.raster_size();
    let geo = GeoTransform::from_gdal(ds.geo_transform().map_err(gerr)?);
    if geo.is_rotated() {
        return Err(HsError::InvalidInput("raster rotado".into()));
    }
    let (c, r) = geo.world_to_pixel(p[0], p[1]);
    if c < 0.0 || r < 0.0 || c >= w as f64 || r >= h as f64 {
        return Ok(None);
    }
    let band = ds.rasterband(1).map_err(gerr)?;
    let v = band
        .read_as::<f32>((c as isize, r as isize), (1, 1), (1, 1), None)
        .map_err(gerr)?
        .data()[0];
    let empty = band.no_data_value().is_some_and(|n| v == n as f32);
    Ok(Some(if empty { f32::NAN } else { v }))
}

/// Escribe un GeoTIFF Float32 comprimido (DEFLATE, en mosaicos).
pub fn write_geotiff(path: &Path, r: &Raster) -> HsResult<()> {
    crate::init();
    let driver = DriverManager::get_driver_by_name("GTiff").map_err(gerr)?;
    let opts = gdal::raster::RasterCreationOptions::from_iter([
        "COMPRESS=DEFLATE",
        "TILED=YES",
        "PREDICTOR=3",
        "BIGTIFF=IF_SAFER",
    ]);
    let mut ds = driver
        .create_with_band_type_with_options::<f32, _>(path, r.width, r.height, 1, &opts)
        .map_err(gerr)?;
    ds.set_geo_transform(&r.geo.to_gdal()).map_err(gerr)?;
    if let Some(c) = &r.crs {
        ds.set_spatial_ref(&c.spatial_ref()?).map_err(gerr)?;
    }
    let mut band = ds.rasterband(1).map_err(gerr)?;
    band.set_no_data_value(Some(NODATA_OUT)).map_err(gerr)?;
    let data: Vec<f32> = r
        .data
        .iter()
        .map(|v| if v.is_nan() { NODATA_OUT as f32 } else { *v })
        .collect();
    let mut buf = Buffer::new((r.width, r.height), data);
    band.write((0, 0), (r.width, r.height), &mut buf)
        .map_err(gerr)?;
    drop(band);
    // Al cerrar se escribe lo que falta: un disco lleno se nota recién acá.
    ds.close().map_err(gerr)
}

/// Lee sólo los metadatos de un raster (rápido): tamaño y CRS declarado.
pub fn probe_raster(path: &Path) -> HsResult<(usize, usize, Option<Crs>)> {
    crate::init();
    let ds = Dataset::open(path).map_err(gerr)?;
    let (w, h) = ds.raster_size();
    let crs = match ds.spatial_ref() {
        Ok(sr) => Some(Crs::from_spatial_ref(&sr)?),
        Err(_) => None,
    };
    Ok((w, h, crs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_stays_inside_the_row() {
        let g = GeoTransform::north_up(0.0, 2.0, 1.0);
        let r = Raster::new(2, 2, g, None, vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        assert_eq!(r.get(1, 0), Some(2.0));
        assert_eq!((r.get(2, 0), r.get(0, 2)), (None, None));
    }

    #[test]
    fn flat_hillshade_equals_sun_elevation_cosine() {
        let v = hillshade([[1.0; 3]; 3], 1.0, 1.0);
        assert!((v as f64 - 45f64.to_radians().sin()).abs() < 1e-6);
    }
}
