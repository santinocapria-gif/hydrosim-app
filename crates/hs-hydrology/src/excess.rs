//! Lluvia neta (escorrentía potencial) sin tránsito: balance vertical de una
//! superficie. **No** es un hidrograma: no hay propagación ni laminación.

use crate::infiltration::InfiltrationState;
use hs_core::{HsError, HsResult};
use hs_model::hydrology::{Hyetograph, Material, Subcatchment};

/// Balance vertical en láminas (m). `rain = infiltration + storage + excess`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ExcessBalance {
    pub rain: f64,
    pub infiltration: f64,
    /// Retenido en depresiones al terminar.
    pub storage: f64,
    /// Lluvia neta que escurre.
    pub excess: f64,
}

impl ExcessBalance {
    pub fn error(&self) -> f64 {
        self.rain - self.infiltration - self.storage - self.excess
    }

    fn add_scaled(&mut self, o: &Self, k: f64) {
        self.rain += o.rain * k;
        self.infiltration += o.infiltration * k;
        self.storage += o.storage * k;
        self.excess += o.excess * k;
    }
}

/// Corre la tormenta sobre un material: por paso infiltra, llena depresiones
/// y lo que sobra escurre de inmediato.
pub fn material_excess(m: &Material, h: &Hyetograph, dt: f64) -> HsResult<ExcessBalance> {
    m.validate()?;
    h.validate()?;
    if !(dt.is_finite() && dt > 0.0) {
        return Err(HsError::InvalidInput("paso de tiempo inválido".into()));
    }
    let mut st = InfiltrationState::new(&m.infiltration);
    let mut b = ExcessBalance::default();
    let end = h.duration_s();
    let n = (end / dt).ceil() as usize;
    for k in 0..n {
        let t0 = k as f64 * dt;
        let step = dt.min(end - t0);
        if step <= 0.0 {
            break;
        }
        let p = h.depth_between(t0, t0 + step);
        let inf = st.step(&m.infiltration, step, p / step, b.storage) * step;
        b.rain += p;
        b.infiltration += inf;
        let left = (b.storage + p - inf).max(0.0);
        b.storage = left.min(m.depression_m);
        b.excess += left - b.storage;
    }
    Ok(b)
}

/// Balance de una subcuenca en m³, ponderado por cobertura.
pub fn subcatchment_excess(
    s: &Subcatchment,
    materials: &[Material],
    h: &Hyetograph,
    dt: f64,
) -> HsResult<ExcessBalance> {
    s.validate()?;
    let mut total = ExcessBalance::default();
    for c in &s.cover {
        let m = materials
            .iter()
            .find(|m| m.id == c.material)
            .ok_or_else(|| {
                HsError::InvalidInput(format!(
                    "la subcuenca {} usa un material inexistente",
                    s.name
                ))
            })?;
        total.add_scaled(&material_excess(m, h, dt)?, c.fraction * s.area_m2);
    }
    Ok(total)
}
