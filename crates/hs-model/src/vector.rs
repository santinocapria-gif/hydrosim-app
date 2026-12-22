//! Geometría vectorial del modelo (Fase 2): edificios, calles, cauces,
//! líneas de quiebre y bordes, importados de CAD o dibujados en la app.
//!
//! Coordenadas en el CRS de la capa (unidades del CRS, normalmente metros).
//! La Z de los vértices sólo es significativa si `has_z` es verdadero.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Vértice `[x, y, z]`.
pub type Vertex = [f64; 3];

/// Clase hidráulica de un elemento. Determina cómo lo usará la malla (Fase 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FeatureClass {
    /// Edificio: se excluye del dominio 2D o se trata como obstrucción.
    Building,
    /// Calle o vereda.
    Street,
    /// Cauce, canal o zanja.
    Channel,
    /// Línea de quiebre del terreno (cordón, borde de terraplén).
    Breakline,
    /// Borde del dominio de cálculo.
    Boundary,
    /// Línea donde se piden perfil y caudal de los resultados.
    Section,
    /// Zona donde la malla usa sólo celdas finas.
    Detail,
    /// Sin clasificar: se conserva pero no interviene en el cálculo.
    Unclassified,
}

impl FeatureClass {
    pub const ALL: [FeatureClass; 8] = [
        FeatureClass::Building,
        FeatureClass::Street,
        FeatureClass::Channel,
        FeatureClass::Breakline,
        FeatureClass::Boundary,
        FeatureClass::Section,
        FeatureClass::Detail,
        FeatureClass::Unclassified,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FeatureClass::Building => "Edificio",
            FeatureClass::Street => "Calle",
            FeatureClass::Channel => "Cauce/canal",
            FeatureClass::Breakline => "Línea de quiebre",
            FeatureClass::Boundary => "Borde del dominio",
            FeatureClass::Section => "Sección de resultados",
            FeatureClass::Detail => "Zona de detalle",
            FeatureClass::Unclassified => "Sin clasificar",
        }
    }
}

/// Geometría simple.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Geometry {
    Point(Vertex),
    LineString(Vec<Vertex>),
    /// Anillos sin repetir el primer vértice al final.
    Polygon {
        exterior: Vec<Vertex>,
        holes: Vec<Vec<Vertex>>,
    },
}

impl Geometry {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Geometry::Point(_) => "Punto",
            Geometry::LineString(_) => "Línea",
            Geometry::Polygon { .. } => "Polígono",
        }
    }

    /// Todos los vértices (anillo exterior, huecos, líneas o punto).
    pub fn vertices(&self) -> Box<dyn Iterator<Item = &Vertex> + '_> {
        match self {
            Geometry::Point(p) => Box::new(std::iter::once(p)),
            Geometry::LineString(v) => Box::new(v.iter()),
            Geometry::Polygon { exterior, holes } => {
                Box::new(exterior.iter().chain(holes.iter().flatten()))
            }
        }
    }

    /// Caja envolvente `[xmin, ymin, xmax, ymax]`.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        let mut b: Option<[f64; 4]> = None;
        for v in self.vertices() {
            let e = b.get_or_insert([v[0], v[1], v[0], v[1]]);
            e[0] = e[0].min(v[0]);
            e[1] = e[1].min(v[1]);
            e[2] = e[2].max(v[0]);
            e[3] = e[3].max(v[1]);
        }
        b
    }
}

/// Elemento vectorial.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    /// Identificador estable dentro de la capa.
    pub id: u64,
    pub class: FeatureClass,
    /// Capa de origen en el CAD, o vacío si se dibujó en la app.
    pub source_layer: String,
    pub geometry: Geometry,
    /// Las Z de los vértices provienen del origen (no son relleno).
    pub has_z: bool,
}

/// Capa vectorial del proyecto.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorLayer {
    pub id: Uuid,
    pub name: String,
    /// Archivo original (CAD) si fue importada.
    pub source_path: Option<String>,
    /// Copia literal dentro del paquete (relativa a la raíz).
    pub source_copy: Option<String>,
    pub crs_label: String,
    pub crs_wkt: String,
    /// Factor aplicado a las coordenadas del origen para llevarlas al CRS.
    pub unit_scale: f64,
    pub created_utc: DateTime<Utc>,
    pub features: Vec<Feature>,
    pub next_feature_id: u64,
    /// Informe de importación: qué se convirtió, qué se omitió y por qué.
    pub import_report: Vec<String>,
}

impl VectorLayer {
    pub fn new(name: impl Into<String>, crs_label: String, crs_wkt: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            source_path: None,
            source_copy: None,
            crs_label,
            crs_wkt,
            unit_scale: 1.0,
            created_utc: Utc::now(),
            features: Vec::new(),
            next_feature_id: 1,
            import_report: Vec::new(),
        }
    }

    /// Agrega un elemento asignándole un id nuevo; devuelve el id.
    pub fn push(
        &mut self,
        class: FeatureClass,
        source_layer: String,
        geometry: Geometry,
        has_z: bool,
    ) -> u64 {
        let id = self.next_feature_id;
        self.next_feature_id += 1;
        self.features.push(Feature {
            id,
            class,
            source_layer,
            geometry,
            has_z,
        });
        id
    }

    pub fn feature(&self, id: u64) -> Option<&Feature> {
        self.features.iter().find(|f| f.id == id)
    }

    pub fn bounds(&self) -> Option<[f64; 4]> {
        self.features
            .iter()
            .filter_map(|f| f.geometry.bounds())
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
    }

    /// Cantidad de elementos por clase.
    pub fn count(&self, class: FeatureClass) -> usize {
        self.features.iter().filter(|f| f.class == class).count()
    }
}
