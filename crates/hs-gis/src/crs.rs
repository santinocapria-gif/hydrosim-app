//! Sistemas de referencia de coordenadas.

use crate::gerr;
use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};
use hs_core::{HsError, HsResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CrsKind {
    Projected,
    Geographic,
    Other,
}

/// CRS resuelto. Se persiste por su `wkt` (WKT2), que no depende de que el
/// código EPSG siga existiendo en futuras versiones de PROJ.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Crs {
    pub name: String,
    pub epsg: Option<i32>,
    pub kind: CrsKind,
    /// Nombre de la unidad lineal (p. ej. "metre"). Para geográficos, "degree".
    pub unit_name: String,
    /// Metros por unidad lineal (1.0 para metros). Sin sentido en geográficos.
    pub meters_per_unit: f64,
    pub wkt: String,
}

impl Crs {
    /// Desde una definición del usuario: `EPSG:5347`, WKT o cadena PROJ.
    pub fn from_user_input(def: &str) -> HsResult<Self> {
        crate::init();
        let def = def.trim();
        if def.is_empty() {
            return Err(HsError::InvalidInput("definición de CRS vacía".into()));
        }
        let sr = SpatialRef::from_definition(def).map_err(gerr)?;
        Self::from_spatial_ref(&sr)
    }

    pub fn from_epsg(code: u32) -> HsResult<Self> {
        crate::init();
        let sr = SpatialRef::from_epsg(code).map_err(gerr)?;
        Self::from_spatial_ref(&sr)
    }

    pub(crate) fn from_spatial_ref(sr: &SpatialRef) -> HsResult<Self> {
        let kind = if sr.is_projected() {
            CrsKind::Projected
        } else if sr.is_geographic() {
            CrsKind::Geographic
        } else {
            CrsKind::Other
        };
        let epsg = match sr.auth_name().as_deref() {
            Some("EPSG") => sr.auth_code().ok(),
            _ => None,
        };
        let (unit_name, meters_per_unit) = match kind {
            CrsKind::Geographic => ("degree".to_string(), f64::NAN),
            _ => (
                sr.linear_units_name().unwrap_or_default(),
                sr.linear_units(),
            ),
        };
        Ok(Self {
            name: sr.name().unwrap_or_else(|| "(sin nombre)".into()),
            epsg,
            kind,
            unit_name,
            meters_per_unit,
            wkt: sr.to_wkt().map_err(gerr)?,
        })
    }

    pub(crate) fn spatial_ref(&self) -> HsResult<SpatialRef> {
        crate::init();
        let mut sr = SpatialRef::from_wkt(&self.wkt).map_err(gerr)?;
        // Siempre (x=este/longitud, y=norte/latitud), independientemente del
        // orden de ejes que declare la autoridad.
        sr.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        Ok(sr)
    }

    /// ¿Es el mismo sistema, aunque esté escrito distinto?
    pub fn same_as(&self, other: &Self) -> HsResult<bool> {
        Ok(self.wkt == other.wkt || self.spatial_ref()? == other.spatial_ref()?)
    }

    /// Texto que lo define y del que se puede volver a leer.
    pub fn definition(&self) -> String {
        match self.epsg {
            Some(c) => format!("EPSG:{c}"),
            None => self.wkt.clone(),
        }
    }

    /// Etiqueta corta para la interfaz.
    pub fn label(&self) -> String {
        match self.epsg {
            Some(c) => format!("EPSG:{c} — {}", self.name),
            None => self.name.clone(),
        }
    }

    /// `true` si las coordenadas están en metros (apto para cálculo hidráulico).
    pub fn is_metric_projected(&self) -> bool {
        self.kind == CrsKind::Projected && (self.meters_per_unit - 1.0).abs() < 1e-9
    }
}

pub(crate) fn transformer(from: &Crs, to: &Crs) -> HsResult<CoordTransform> {
    CoordTransform::new(&from.spatial_ref()?, &to.spatial_ref()?).map_err(gerr)
}

/// Transforma coordenadas en el lugar, de `from` a `to`.
pub fn transform(from: &Crs, to: &Crs, xs: &mut [f64], ys: &mut [f64]) -> HsResult<()> {
    if xs.len() != ys.len() {
        return Err(HsError::InvalidInput("xs e ys de distinta longitud".into()));
    }
    if xs.is_empty() {
        return Ok(());
    }
    let t = transformer(from, to)?;
    let mut zs = vec![0.0; xs.len()];
    t.transform_coords(xs, ys, &mut zs).map_err(gerr)
}

/// CRS de uso habitual en Argentina, para el selector manual.
/// (código EPSG, descripción). Códigos y nombres verificados contra `proj.db`
/// (PROJ 9.6) por el test `argentina_crs_list_matches_proj_db`.
pub const ARGENTINA_CRS: &[(u32, &str)] = &[
    (5343, "POSGAR 2007 / Argentina 1"),
    (5344, "POSGAR 2007 / Argentina 2"),
    (5345, "POSGAR 2007 / Argentina 3"),
    (5346, "POSGAR 2007 / Argentina 4"),
    (5347, "POSGAR 2007 / Argentina 5"),
    (5348, "POSGAR 2007 / Argentina 6"),
    (5349, "POSGAR 2007 / Argentina 7"),
    (22181, "POSGAR 94 / Argentina 1"),
    (22182, "POSGAR 94 / Argentina 2"),
    (22183, "POSGAR 94 / Argentina 3"),
    (22184, "POSGAR 94 / Argentina 4"),
    (22185, "POSGAR 94 / Argentina 5"),
    (22186, "POSGAR 94 / Argentina 6"),
    (22187, "POSGAR 94 / Argentina 7"),
    (22171, "POSGAR 98 / Argentina 1"),
    (22172, "POSGAR 98 / Argentina 2"),
    (22173, "POSGAR 98 / Argentina 3"),
    (22174, "POSGAR 98 / Argentina 4"),
    (22175, "POSGAR 98 / Argentina 5"),
    (22176, "POSGAR 98 / Argentina 6"),
    (22177, "POSGAR 98 / Argentina 7"),
    (9498, "POSGAR 2007 / CABA 2019"),
    (9265, "POSGAR 2007 / UTM zone 19S"),
    (22191, "Campo Inchauspe / Argentina 1"),
    (22192, "Campo Inchauspe / Argentina 2"),
    (22193, "Campo Inchauspe / Argentina 3"),
    (22194, "Campo Inchauspe / Argentina 4"),
    (22195, "Campo Inchauspe / Argentina 5"),
    (22196, "Campo Inchauspe / Argentina 6"),
    (22197, "Campo Inchauspe / Argentina 7"),
    (32719, "WGS 84 / UTM zone 19S"),
    (32720, "WGS 84 / UTM zone 20S"),
    (32721, "WGS 84 / UTM zone 21S"),
    (5340, "POSGAR 2007 (geográficas)"),
    (4326, "WGS 84 (geográficas)"),
];
