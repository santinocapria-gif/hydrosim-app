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

    /// Mayor valor entre dos instantes.
    pub fn max_between(&self, t0: f64, t1: f64) -> f64 {
        let p = &self.points;
        let inside = p.partition_point(|q| q.0 <= t0)..p.partition_point(|q| q.0 < t1);
        p.get(inside)
            .unwrap_or_default()
            .iter()
            .map(|q| q.1)
            .fold(self.at(t0).max(self.at(t1)), f64::max)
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

/// Curva nivel–caudal de una sección de salida.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RatingCurve {
    /// Pares (cota del agua en m, caudal total en m³/s), crecientes.
    pub points: Vec<(f64, f64)>,
}

impl RatingCurve {
    /// Caudal para una cota. Por debajo del primer punto, nada; por encima
    /// del último, el del último.
    pub fn at(&self, level: f64) -> f64 {
        if level < self.points[0].0 {
            0.0
        } else {
            interpolate(&self.points, level)
        }
    }

    /// Cota del último punto (m).
    pub fn top(&self) -> f64 {
        self.points[self.points.len() - 1].0
    }

    pub fn validate(&self) -> HsResult<()> {
        let finite = self
            .points
            .iter()
            .all(|p| p.0.is_finite() && p.1.is_finite() && p.1 >= 0.0);
        let rising = self
            .points
            .windows(2)
            .all(|w| w[1].0 > w[0].0 && w[1].1 >= w[0].1);
        check(
            self.points.len() >= 2 && finite && rising,
            "la curva nivel–caudal necesita al menos dos puntos, con niveles crecientes y caudales que no bajen",
        )?;
        check(
            self.points[0].1 == 0.0,
            "la curva nivel–caudal debe empezar en caudal cero",
        )
    }
}

/// Ecuaciones del movimiento en la superficie.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Equations {
    /// Aguas someras completas.
    #[default]
    Full,
    /// Inercial local: sin aceleración convectiva. Aproximada, para flujo
    /// lento; más rápida.
    LocalInertial,
}

impl Equations {
    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "Completas",
            Self::LocalInertial => "Inercial local (aproximada)",
        }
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
    /// Salida con el caudal de una curva según el nivel en el borde.
    Rating(RatingCurve),
}

impl BoundaryCondition {
    pub fn label(&self) -> &'static str {
        match self {
            Self::FreeFall => "Descarga libre",
            Self::NormalDepth { .. } => "Tirante normal",
            Self::Discharge(_) => "Caudal entrante",
            Self::Stage(_) => "Nivel impuesto",
            Self::Rating(_) => "Curva nivel–caudal",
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
            Self::Rating(c) => c.validate(),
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

/// Celdas más grandes donde el detalle no hace falta. Quedan finas alrededor
/// del contorno, los edificios, las bocas de la red, los cambios de material y
/// las zonas de detalle ([`FeatureClass::Detail`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Coarsening {
    /// Celdas hasta 2, 4 u 8 veces más grandes (1, 2 o 3).
    pub levels: u8,
    /// Cuánto puede apartarse el terreno de un plano, o cuánto puede medir un
    /// escalón, dentro de una celda grande (m).
    pub relief_m: f64,
}

impl Default for Coarsening {
    fn default() -> Self {
        Self {
            levels: 2,
            relief_m: 0.1,
        }
    }
}

impl Coarsening {
    pub const MAX_LEVELS: u8 = 3;

    /// Cuántas veces más grandes pueden ser las celdas.
    pub fn factor(&self) -> u32 {
        1 << self.levels
    }

    fn validate(&self) -> HsResult<()> {
        check(
            (1..=Self::MAX_LEVELS).contains(&self.levels),
            "las celdas pueden ser hasta 2, 4 u 8 veces más grandes",
        )?;
        check(
            self.relief_m.is_finite() && self.relief_m >= 0.0,
            "el desnivel que se puede perder no puede ser negativo",
        )
    }
}

/// Líneas de quiebre de una capa que contienen el agua: cordones, muros y
/// terraplenes más angostos que la celda. Las celdas que cruzan suben hasta su
/// coronamiento.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CrestLines {
    /// Se usan sus líneas y contornos de clase [`FeatureClass::Breakline`].
    pub layer: Uuid,
    /// Altura sobre el terreno (m); `None`: vale la cota de los vértices.
    pub height_m: Option<f64>,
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
    #[serde(default)]
    pub equations: Equations,
    /// `None`: todas las celdas del mismo tamaño.
    #[serde(default)]
    pub coarsening: Option<Coarsening>,
    #[serde(default)]
    pub crests: Vec<CrestLines>,
}

impl SurfaceModel {
    /// Capas vectoriales de las que toma algo.
    pub fn layers(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.building_layers
            .iter()
            .copied()
            .chain(self.zones.iter().map(|z| z.layer))
            .chain(self.crests.iter().map(|c| c.layer))
            .chain(self.boundaries.iter().map(|b| b.line.layer))
            .chain(self.domain.map(|d| d.layer))
    }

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
        if let Some(c) = &self.coarsening {
            c.validate()?;
            check(
                self.equations == Equations::Full,
                "la inercial local necesita todas las celdas del mismo tamaño",
            )?;
        }
        check(
            self.crests
                .iter()
                .all(|c| c.height_m.is_none_or(|h| positive(h) && h <= 100.0)),
            "la altura de cordones y muros debe ser positiva y de hasta 100 m",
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
