//! Datos de hidrología (Fase 3): infiltración, materiales, tormentas y
//! subcuencas. Todo en SI (m, s, m/s); la interfaz convierte a mm y mm/h.

use hs_core::{HsError, HsResult};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// mm/h → m/s.
pub const MM_H: f64 = 1.0 / 3.6e6;
/// mm → m.
pub const MM: f64 = 1e-3;

fn check(ok: bool, msg: &str) -> HsResult<()> {
    if ok {
        Ok(())
    } else {
        Err(HsError::InvalidInput(msg.into()))
    }
}

/// Parámetros de infiltración. Cada método lleva sólo los suyos.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum InfiltrationModel {
    /// Superficie impermeable.
    Impervious,
    /// Tasa constante.
    Constant { rate_m_s: f64 },
    /// Horton: `f = fmin + (f0 − fmin)·e^(−k·t)`.
    Horton {
        f0_m_s: f64,
        fmin_m_s: f64,
        decay_1_s: f64,
        /// Tiempo de secado de suelo saturado a 98 % seco.
        dry_time_s: f64,
        /// Infiltración total máxima; `None` = sin límite.
        max_total_m: Option<f64>,
    },
    /// Green-Ampt.
    GreenAmpt {
        suction_m: f64,
        ks_m_s: f64,
        /// Déficit inicial de humedad (fracción).
        deficit: f64,
    },
    /// Número de Curva (NRCS) en la forma incremental de SWMM.
    CurveNumber { cn: f64, dry_time_s: f64 },
}

impl InfiltrationModel {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Impervious => "Impermeable",
            Self::Constant { .. } => "Constante",
            Self::Horton { .. } => "Horton",
            Self::GreenAmpt { .. } => "Green-Ampt",
            Self::CurveNumber { .. } => "Número de Curva",
        }
    }

    pub fn validate(&self) -> HsResult<()> {
        let pos = |v: f64| v.is_finite() && v >= 0.0;
        match *self {
            Self::Impervious => Ok(()),
            Self::Constant { rate_m_s } => check(pos(rate_m_s), "tasa constante inválida"),
            Self::Horton {
                f0_m_s,
                fmin_m_s,
                decay_1_s,
                dry_time_s,
                max_total_m,
            } => {
                check(
                    pos(f0_m_s) && pos(fmin_m_s) && pos(decay_1_s) && pos(dry_time_s),
                    "Horton: parámetros negativos o no finitos",
                )?;
                check(f0_m_s >= fmin_m_s, "Horton: f0 debe ser ≥ fmin")?;
                check(
                    max_total_m.is_none_or(|m| m.is_finite() && m > 0.0),
                    "Horton: el máximo total debe ser positivo",
                )
            }
            Self::GreenAmpt {
                suction_m,
                ks_m_s,
                deficit,
            } => {
                check(pos(suction_m), "Green-Ampt: succión inválida")?;
                check(pos(ks_m_s) && ks_m_s > 0.0, "Green-Ampt: Ks debe ser > 0")?;
                check(
                    (0.0..=1.0).contains(&deficit),
                    "Green-Ampt: el déficit debe estar entre 0 y 1",
                )
            }
            Self::CurveNumber { cn, dry_time_s } => {
                check(
                    (10.0..=99.0).contains(&cn),
                    "Número de Curva fuera de 10–99",
                )?;
                check(
                    dry_time_s.is_finite() && dry_time_s > 0.0,
                    "CN: tiempo de secado debe ser > 0",
                )
            }
        }
    }
}

/// Material de superficie.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub id: Uuid,
    pub name: String,
    /// Rugosidad de Manning (s/m^⅓).
    pub manning_n: f64,
    /// Almacenamiento en depresiones (m).
    pub depression_m: f64,
    pub infiltration: InfiltrationModel,
    /// De dónde salen los valores. Vacío = sin documentar (se advierte).
    pub source: String,
}

impl Material {
    pub fn validate(&self) -> HsResult<()> {
        check(!self.name.trim().is_empty(), "material sin nombre")?;
        check(
            self.manning_n.is_finite() && self.manning_n > 0.0,
            "Manning debe ser > 0",
        )?;
        check(
            self.depression_m.is_finite() && self.depression_m >= 0.0,
            "almacenamiento en depresiones inválido",
        )?;
        self.infiltration.validate()
    }
}

/// Hietograma: intensidad constante entre bordes de tiempo consecutivos.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hyetograph {
    /// Bordes de los intervalos (s), n+1 valores crecientes.
    pub edges_s: Vec<f64>,
    /// Intensidad de cada intervalo (m/s), n valores.
    pub intensity_m_s: Vec<f64>,
}

impl Hyetograph {
    pub fn new(edges_s: Vec<f64>, intensity_m_s: Vec<f64>) -> HsResult<Self> {
        let h = Self {
            edges_s,
            intensity_m_s,
        };
        h.validate()?;
        Ok(h)
    }

    pub fn validate(&self) -> HsResult<()> {
        check(
            !self.intensity_m_s.is_empty() && self.edges_s.len() == self.intensity_m_s.len() + 1,
            "hietograma vacío o inconsistente",
        )?;
        check(
            self.edges_s.iter().all(|t| t.is_finite())
                && self.edges_s[0] >= 0.0
                && self.edges_s.windows(2).all(|w| w[1] > w[0]),
            "los tiempos del hietograma deben ser crecientes y no negativos",
        )?;
        check(
            self.intensity_m_s
                .iter()
                .all(|i| i.is_finite() && *i >= 0.0),
            "hay intensidades negativas o no numéricas",
        )
    }

    /// Lámina caída entre `t0` y `t1` (m), exacta.
    pub fn depth_between(&self, t0: f64, t1: f64) -> f64 {
        let first = self.edges_s.partition_point(|e| *e <= t0).saturating_sub(1);
        self.edges_s[first..]
            .windows(2)
            .zip(&self.intensity_m_s[first..])
            .take_while(|(w, _)| w[0] < t1)
            .map(|(w, i)| (t1.min(w[1]) - t0.max(w[0])).max(0.0) * i)
            .sum()
    }

    /// Intensidad en un instante (m/s). En un borde vale la del intervalo que
    /// empieza; fuera de la tormenta, cero.
    pub fn intensity_at(&self, t: f64) -> f64 {
        self.edges_s
            .partition_point(|e| *e <= t)
            .checked_sub(1)
            .and_then(|k| self.intensity_m_s.get(k))
            .copied()
            .unwrap_or(0.0)
    }

    pub fn total_depth_m(&self) -> f64 {
        self.edges_s
            .windows(2)
            .zip(&self.intensity_m_s)
            .map(|(w, i)| (w[1] - w[0]) * i)
            .sum()
    }

    pub fn duration_s(&self) -> f64 {
        self.edges_s.last().copied().unwrap_or(0.0)
    }

    pub fn peak_m_s(&self) -> f64 {
        self.intensity_m_s.iter().copied().fold(0.0, f64::max)
    }
}

/// Tormenta del proyecto.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Storm {
    pub id: Uuid,
    pub name: String,
    pub hyetograph: Hyetograph,
    /// Cómo se construyó (método, parámetros y fuente).
    pub description: String,
}

impl Storm {
    pub fn validate(&self) -> HsResult<()> {
        check(!self.name.trim().is_empty(), "tormenta sin nombre")?;
        self.hyetograph.validate()
    }
}

/// Fracción de una subcuenca cubierta por un material.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cover {
    pub material: Uuid,
    pub fraction: f64,
}

/// Subcuenca, dibujada o delimitada automáticamente.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subcatchment {
    pub id: Uuid,
    pub name: String,
    pub area_m2: f64,
    /// Suma de fracciones = 1.
    pub cover: Vec<Cover>,
    /// Origen del área: ingresada, polígono o delimitación D8.
    pub origin: String,
}

impl Subcatchment {
    pub fn validate(&self) -> HsResult<()> {
        check(!self.name.trim().is_empty(), "subcuenca sin nombre")?;
        check(
            self.area_m2.is_finite() && self.area_m2 > 0.0,
            "el área de la subcuenca debe ser > 0",
        )?;
        check(
            self.cover.iter().all(|c| (0.0..=1.0).contains(&c.fraction)),
            "fracciones de cobertura fuera de 0–1",
        )?;
        let s: f64 = self.cover.iter().map(|c| c.fraction).sum();
        check(
            (s - 1.0).abs() < 1e-6,
            "las fracciones de cobertura deben sumar 100 %",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intensity_at_each_moment() {
        let h = Hyetograph::new(vec![60.0, 120.0, 180.0], vec![1.0, 3.0]).unwrap();
        let at = [0.0, 60.0, 119.0, 120.0, 179.0, 180.0, 500.0];
        assert_eq!(
            at.map(|t| h.intensity_at(t)),
            [0.0, 1.0, 1.0, 3.0, 3.0, 0.0, 0.0]
        );
    }
}
