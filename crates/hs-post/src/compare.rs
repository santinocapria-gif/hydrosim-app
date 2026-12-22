//! Diferencias entre dos corridas.

use hs_core::{HsError, HsResult};
use hs_gis::Raster;
use hs_simulation::{Field, Run};

/// Diferencia de tirante máximo por debajo de la cual no hay cambio (m).
pub const SAME: f64 = 0.01;

/// Áreas en m²; "más" y "menos" se refieren a la segunda corrida.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// Tirante máximo de la segunda menos el de la primera (m), en la malla de
    /// la primera. `NaN` donde ninguna tiene agua o falta alguna.
    pub difference: Raster,
    pub deeper: f64,
    pub shallower: f64,
    /// Con agua sólo en la segunda, y sólo en la primera.
    pub newly_wet: f64,
    pub newly_dry: f64,
    /// Área con agua en cada una.
    pub wet: [f64; 2],
    /// Mayor aumento y mayor baja (m).
    pub most: f64,
    pub least: f64,
    /// Las mallas no coinciden: se tomó la celda de la segunda que contiene
    /// cada centro de la primera.
    pub resampled: bool,
    /// Área de la primera sin correspondencia en la segunda.
    pub outside: f64,
}

/// Compara los tirantes máximos. Seco es menos de `min`.
pub fn compare(a: &Run, b: &Run, min: f64) -> HsResult<Comparison> {
    let (first, second) = (a.load(Field::MaxDepth)?, b.load(Field::MaxDepth)?);
    let (Some(ca), Some(cb)) = (&first.crs, &second.crs) else {
        return Err(HsError::CorruptProject("la corrida no tiene CRS".into()));
    };
    if !ca.same_as(cb)? {
        return Err(HsError::InvalidInput(
            "las corridas están en sistemas de coordenadas distintos".into(),
        ));
    }
    let resampled =
        (first.width, first.height, first.geo) != (second.width, second.height, second.geo);
    let area = first.cell_size().powi(2);
    let mut out = Comparison {
        difference: first.clone(),
        deeper: 0.0,
        shallower: 0.0,
        newly_wet: 0.0,
        newly_dry: 0.0,
        wet: [0.0; 2],
        most: 0.0,
        least: 0.0,
        resampled,
        outside: 0.0,
    };
    let mut matched = false;
    for (k, d) in out.difference.data.iter_mut().enumerate() {
        let h = std::mem::replace(d, f32::NAN) as f64;
        if h.is_nan() {
            continue;
        }
        let other = if resampled {
            let (c, r) = ((k % first.width) as f64, (k / first.width) as f64);
            let (x, y) = first.geo.pixel_center(c, r);
            let (c, r) = second.geo.world_to_pixel(x, y);
            if c < 0.0 || r < 0.0 {
                None
            } else {
                second.get(c as usize, r as usize)
            }
        } else {
            Some(second.data[k])
        };
        let Some(g) = other.map(f64::from).filter(|g| !g.is_nan()) else {
            out.outside += area;
            continue;
        };
        matched = true;
        let (wa, wb) = (h >= min, g >= min);
        out.wet[0] += if wa { area } else { 0.0 };
        out.wet[1] += if wb { area } else { 0.0 };
        if !wa && !wb {
            continue;
        }
        let e = g - h;
        *d = e as f32;
        out.most = out.most.max(e);
        out.least = out.least.min(e);
        if e > SAME {
            out.deeper += area;
        } else if e < -SAME {
            out.shallower += area;
        }
        if wb && !wa {
            out.newly_wet += area;
        } else if wa && !wb {
            out.newly_dry += area;
        }
    }
    if !matched {
        return Err(HsError::InvalidInput(
            "las corridas no se superponen: no hay nada que comparar".into(),
        ));
    }
    Ok(out)
}
