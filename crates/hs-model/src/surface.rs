//! Datos del modelo de superficie 2D (Fase 4).

use crate::vector::FeatureClass;
use hs_core::{HsError, HsResult};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
        interpolate(&self.points, t)
    }

    pub fn max(&self) -> f64 {
        self.points
            .iter()
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max)
    }
}

/// Interpolación lineal en una tabla no vacía, constante fuera de sus extremos.
pub(crate) fn interpolate(p: &[(f64, f64)], x: f64) -> f64 {
    let k = p.partition_point(|q| q.0 <= x);
    if k == 0 {
        p[0].1
    } else if k == p.len() {
        p[k - 1].1
    } else {
        let (a, b) = (p[k - 1], p[k]);
        a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0)
    }
}

/// Condición de borde del dominio 2D.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BoundaryCondition {
    /// Descarga libre (régimen crítico en el borde).
    FreeFall,
    /// Salida con tirante normal para la pendiente dada (m/m).
    NormalDepth { slope: f64 },
    /// Caudal entrante total (m³/s).
    Discharge(TimeSeries),
    /// Nivel de agua impuesto (cota, m).
    Stage(TimeSeries),
}

impl BoundaryCondition {
    pub fn label(&self) -> &'static str {
        match self {
            Self::FreeFall => "Descarga libre",
            Self::NormalDepth { .. } => "Tirante normal",
            Self::Discharge(_) => "Caudal entrante",
            Self::Stage(_) => "Nivel impuesto",
        }
    }

    pub fn validate(&self) -> HsResult<()> {
        match self {
            Self::FreeFall => Ok(()),
            Self::NormalDepth { slope } => check(
                slope.is_finite() && *slope > 0.0,
                "la pendiente de salida debe ser positiva",
            ),
            Self::Discharge(q) => {
                q.validate()?;
                check(
                    q.points.iter().all(|p| p.1 >= 0.0),
                    "el caudal de entrada no puede ser negativo",
                )
            }
            Self::Stage(h) => h.validate(),
        }
    }
}

/// Elemento de una capa vectorial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureRef {
    pub layer: Uuid,
    pub feature: u64,
}

/// Material asignado a los polígonos de una clase dentro de una capa.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialZone {
    pub layer: Uuid,
    pub class: FeatureClass,
    pub material: Uuid,
}

/// Condición aplicada donde una línea toca el contorno del dominio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoundaryLine {
    pub name: String,
    pub line: FeatureRef,
    pub condition: BoundaryCondition,
}

/// Modelo de superficie 2D: qué se discretiza y cómo se corre.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceModel {
    pub id: Uuid,
    pub name: String,
    pub terrain: Uuid,
    /// Tamaño de celda (m).
    pub cell_size: f64,
    /// Polígono del dominio; `None` = todo el terreno.
    pub domain: Option<FeatureRef>,
    /// Capas cuyos polígonos de clase Edificio bloquean el flujo.
    pub building_layers: Vec<Uuid>,
    pub default_material: Uuid,
    /// En orden: las últimas pisan a las primeras.
    pub zones: Vec<MaterialZone>,
    pub boundaries: Vec<BoundaryLine>,
    /// Condición del resto del contorno; `None` = pared.
    pub perimeter: Option<BoundaryCondition>,
    pub storm: Option<Uuid>,
    pub duration_s: f64,
    pub output_every_s: f64,
    /// Red de drenaje acoplada (Fase 5).
    #[serde(default)]
    pub network: Option<Uuid>,
    /// Paso de la red y del intercambio (s); `None` = automático.
    #[serde(default)]
    pub network_step_s: Option<f64>,
}

impl SurfaceModel {
    pub fn validate(&self) -> HsResult<()> {
        let positive = |v: f64| v.is_finite() && v > 0.0;
        check(!self.name.trim().is_empty(), "modelo sin nombre")?;
        check(
            positive(self.cell_size),
            "el tamaño de celda debe ser positivo",
        )?;
        check(positive(self.duration_s), "la duración debe ser positiva")?;
        check(
            positive(self.output_every_s),
            "el intervalo de salida debe ser positivo",
        )?;
        check(
            self.network_step_s.is_none_or(positive),
            "el paso de la red debe ser positivo",
        )?;
        for b in &self.boundaries {
            b.condition.validate().map_err(|e| match e {
                HsError::InvalidInput(m) => {
                    HsError::InvalidInput(format!("borde '{}': {m}", b.name))
                }
                e => e,
            })?;
        }
        if let Some(p) = &self.perimeter {
            p.validate()?;
            check(
                matches!(
                    p,
                    BoundaryCondition::FreeFall | BoundaryCondition::NormalDepth { .. }
                ),
                "el resto del contorno sólo puede ser pared o salida",
            )?;
        }
        Ok(())
    }
}

fn check(ok: bool, msg: &str) -> HsResult<()> {
    if ok {
        Ok(())
    } else {
        Err(HsError::InvalidInput(msg.into()))
    }
}
