//! `hs-model`: modelo de dominio. Sólo datos y validación; sin E/S.
//!
//! Un módulo por tema; ver DEVELOPMENT_ROADMAP para la fase de cada uno.

use chrono::{DateTime, Utc};
use hs_core::{HsError, HsResult};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod hydrology;
pub mod network;
pub mod surface;
pub mod terrain;
pub mod vector;

/// Metadatos del proyecto.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub author: String,
    pub created_utc: DateTime<Utc>,
    pub modified_utc: DateTime<Utc>,
    /// CRS del proyecto como definición textual (p. ej. "EPSG:5347").
    /// `None` hasta que se importe o elija uno (Fase 2).
    pub crs: Option<String>,
}

impl ProjectInfo {
    pub fn new(name: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            author: String::new(),
            created_utc: now,
            modified_utc: now,
            crs: None,
        }
    }
}

/// Escenario: variante del modelo que se puede simular y comparar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scenario {
    pub id: Uuid,
    pub name: String,
    pub description: String,
}

impl Scenario {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
        }
    }
}

/// Proyecto completo en memoria.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub info: ProjectInfo,
    pub scenarios: Vec<Scenario>,
    /// Capas de terreno (Fase 2). Ver [`terrain`].
    #[serde(default)]
    pub terrains: Vec<terrain::TerrainLayer>,
    /// Capas vectoriales (Fase 2). Ver [`vector`].
    #[serde(default)]
    pub vectors: Vec<vector::VectorLayer>,
    /// Materiales de superficie (Fase 3). Ver [`hydrology`].
    #[serde(default)]
    pub materials: Vec<hydrology::Material>,
    /// Tormentas (Fase 3).
    #[serde(default)]
    pub storms: Vec<hydrology::Storm>,
    /// Subcuencas (Fase 3).
    #[serde(default)]
    pub subcatchments: Vec<hydrology::Subcatchment>,
    /// Modelos de superficie 2D (Fase 4). Ver [`surface`].
    #[serde(default)]
    pub surface_models: Vec<surface::SurfaceModel>,
    /// Redes de drenaje (Fase 5). Ver [`network`].
    #[serde(default)]
    pub networks: Vec<network::Network>,
}

impl Project {
    /// Proyecto nuevo con un escenario "Base".
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            info: ProjectInfo::new(name),
            scenarios: vec![Scenario::new("Base")],
            terrains: Vec::new(),
            vectors: Vec::new(),
            materials: Vec::new(),
            storms: Vec::new(),
            subcatchments: Vec::new(),
            surface_models: Vec::new(),
            networks: Vec::new(),
        }
    }

    /// Valida invariantes del modelo antes de guardar o simular.
    pub fn validate(&self) -> HsResult<()> {
        if self.info.name.trim().is_empty() {
            return Err(HsError::InvalidInput(
                "el nombre del proyecto está vacío".into(),
            ));
        }
        if self.scenarios.is_empty() {
            return Err(HsError::InvalidInput(
                "el proyecto debe tener al menos un escenario".into(),
            ));
        }
        let mut names = std::collections::HashSet::new();
        for s in &self.scenarios {
            if s.name.trim().is_empty() {
                return Err(HsError::InvalidInput("escenario sin nombre".into()));
            }
            if !names.insert(s.name.trim().to_lowercase()) {
                return Err(HsError::InvalidInput(format!(
                    "escenario duplicado: {}",
                    s.name
                )));
            }
        }
        let mut ids = std::collections::HashSet::new();
        for t in &self.terrains {
            if !ids.insert(t.id) {
                return Err(HsError::InvalidInput(format!(
                    "terreno duplicado: {}",
                    t.id
                )));
            }
            if let Some(parent) = t.derived_from
                && !self.terrains.iter().any(|o| o.id == parent)
            {
                return Err(HsError::InvalidInput(format!(
                    "el terreno {} deriva de uno inexistente",
                    t.name
                )));
            }
        }
        let mut ids = std::collections::HashSet::new();
        for v in &self.vectors {
            if !ids.insert(v.id) {
                return Err(HsError::InvalidInput(format!(
                    "capa vectorial duplicada: {}",
                    v.id
                )));
            }
            let mut fids = std::collections::HashSet::new();
            for f in &v.features {
                if !fids.insert(f.id) || f.id >= v.next_feature_id {
                    return Err(HsError::InvalidInput(format!(
                        "id de elemento inválido {} en la capa {}",
                        f.id, v.name
                    )));
                }
            }
        }
        self.validate_hydrology()
    }

    fn validate_hydrology(&self) -> HsResult<()> {
        let named = |what: &str, name: &str, r: HsResult<()>| {
            r.map_err(|e| match e {
                HsError::InvalidInput(m) => HsError::InvalidInput(format!("{what} '{name}': {m}")),
                e => e,
            })
        };
        let mut ids = std::collections::HashSet::new();
        let mut unique = |what: &str, name: &str, id: Uuid| {
            if ids.insert(id) {
                Ok(())
            } else {
                Err(HsError::InvalidInput(format!("{what} duplicado: {name}")))
            }
        };
        for m in &self.materials {
            unique("material", &m.name, m.id)?;
            named("material", &m.name, m.validate())?;
        }
        for s in &self.storms {
            unique("tormenta", &s.name, s.id)?;
            named("tormenta", &s.name, s.validate())?;
        }
        for s in &self.subcatchments {
            unique("subcuenca", &s.name, s.id)?;
            named("subcuenca", &s.name, s.validate())?;
            if s.cover
                .iter()
                .any(|c| !self.materials.iter().any(|m| m.id == c.material))
            {
                return Err(HsError::InvalidInput(format!(
                    "la subcuenca '{}' usa un material inexistente",
                    s.name
                )));
            }
        }
        for n in &self.networks {
            unique("red", &n.name, n.id)?;
            if n.name.trim().is_empty() {
                return Err(HsError::InvalidInput("red sin nombre".into()));
            }
            named("red", &n.name, n.validate())?;
        }
        for s in &self.surface_models {
            unique("modelo 2D", &s.name, s.id)?;
            named("modelo 2D", &s.name, s.validate())?;
            let missing = if !self.terrains.iter().any(|t| t.id == s.terrain) {
                "terreno"
            } else if std::iter::once(&s.default_material)
                .chain(s.zones.iter().map(|z| &z.material))
                .any(|id| !self.materials.iter().any(|m| m.id == *id))
            {
                "material"
            } else if s
                .storm
                .is_some_and(|id| !self.storms.iter().any(|t| t.id == id))
            {
                "tormenta"
            } else if s
                .network
                .is_some_and(|id| !self.networks.iter().any(|n| n.id == id))
            {
                "red"
            } else {
                continue;
            };
            return Err(HsError::InvalidInput(format!(
                "el modelo 2D '{}' se refiere a {missing} inexistente",
                s.name
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_project_is_valid() {
        Project::new("Barrio Norte").validate().unwrap();
    }

    #[test]
    fn rejects_duplicate_scenarios() {
        let mut p = Project::new("P");
        p.scenarios.push(Scenario::new("base"));
        assert!(p.validate().is_err());
    }

    #[test]
    fn rejects_empty_name() {
        assert!(Project::new("  ").validate().is_err());
    }
}
