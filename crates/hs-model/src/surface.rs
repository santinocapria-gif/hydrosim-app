//! Datos del modelo de superficie 2D (Fase 4).

use hs_core::{HsError, HsResult};
use serde::{Deserialize, Serialize};

/// Serie temporal con interpolación lineal; constante fuera de los extremos.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeSeries {
    /// Pares (tiempo en s, valor), con tiempos crecientes.
    pub points: Vec<(f64, f64)>,
}

impl TimeSeries {
    pub fn new(points: Vec<(f64, f64)>) -> HsResult<Self> {
        let s = Self { points };
        s.validate()?;
        Ok(s)
    }

    pub fn constant(value: f64) -> Self {
        Self {
            points: vec![(0.0, value)],
        }
    }

    pub fn validate(&self) -> HsResult<()> {
        let ok = !self.points.is_empty()
            && self
                .points
                .iter()
                .all(|p| p.0.is_finite() && p.1.is_finite())
            && self.points.windows(2).all(|w| w[1].0 > w[0].0);
        if ok {
            Ok(())
        } else {
            Err(HsError::InvalidInput(
                "la serie temporal necesita tiempos crecientes y valores numéricos".into(),
            ))
        }
    }

    pub fn at(&self, t: f64) -> f64 {
        let p = &self.points;
        let k = p.partition_point(|q| q.0 <= t);
        if k == 0 {
            p[0].1
        } else if k == p.len() {
            p[k - 1].1
        } else {
            let (a, b) = (p[k - 1], p[k]);
            a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0)
        }
    }

    pub fn max(&self) -> f64 {
        self.points
            .iter()
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max)
    }
}
