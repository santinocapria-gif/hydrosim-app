//! Valores publicados para completar materiales. Son órdenes de magnitud de
//! tablas generales, no datos del sitio: conviene reemplazarlos por ensayos.
//!
//! Transcriptos del *SWMM 5 User's Manual*, apéndice A (EPA, dominio público),
//! tablas A.2, A.5 y A.6.

use hs_model::hydrology::{InfiltrationModel, MM, MM_H};

const MM_PER_IN: f64 = 25.4;

pub const SOIL_SOURCE: &str =
    "Rawls et al. (1983), J. Hyd. Engr. 109:1316 (SWMM 5, tabla A.2); déficit = φ − CC";
pub const OVERLAND_N_SOURCE: &str = "McCuen et al. (1996), FHWA-SA-96-067 (SWMM 5, tabla A.6)";
pub const DEPRESSION_SOURCE: &str = "ASCE (1992), rango medio (SWMM 5, tabla A.5)";

/// Suelo por clase textural.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Soil {
    pub name: &'static str,
    /// Conductividad hidráulica saturada (in/h, como en la fuente).
    pub k_in_h: f64,
    /// Succión en el frente húmedo (in).
    pub suction_in: f64,
    pub porosity: f64,
    pub field_capacity: f64,
    pub wilting: f64,
}

impl Soil {
    /// Green-Ampt con el suelo a capacidad de campo (drenado, no seco).
    pub fn green_ampt(&self) -> InfiltrationModel {
        InfiltrationModel::GreenAmpt {
            suction_m: self.suction_in * MM_PER_IN * MM,
            ks_m_s: self.k_in_h * MM_PER_IN * MM_H,
            deficit: self.porosity - self.field_capacity,
        }
    }
}

const fn soil(
    name: &'static str,
    k_in_h: f64,
    suction_in: f64,
    porosity: f64,
    field_capacity: f64,
    wilting: f64,
) -> Soil {
    Soil {
        name,
        k_in_h,
        suction_in,
        porosity,
        field_capacity,
        wilting,
    }
}

pub const SOILS: &[Soil] = &[
    soil("Arena", 4.74, 1.93, 0.437, 0.062, 0.024),
    soil("Arena franca", 1.18, 2.40, 0.437, 0.105, 0.047),
    soil("Franco arenoso", 0.43, 4.33, 0.453, 0.190, 0.085),
    soil("Franco", 0.13, 3.50, 0.463, 0.232, 0.116),
    soil("Franco limoso", 0.26, 6.69, 0.501, 0.284, 0.135),
    soil("Franco arcillo-arenoso", 0.06, 8.66, 0.398, 0.244, 0.136),
    soil("Franco arcilloso", 0.04, 8.27, 0.464, 0.310, 0.187),
    soil("Franco arcillo-limoso", 0.04, 10.63, 0.471, 0.342, 0.210),
    soil("Arcillo-arenoso", 0.02, 9.45, 0.430, 0.321, 0.221),
    soil("Arcillo-limoso", 0.02, 11.42, 0.479, 0.371, 0.251),
    soil("Arcilla", 0.01, 12.60, 0.475, 0.378, 0.265),
];

/// Manning para flujo superficial laminar (no para cauces).
pub const OVERLAND_N: &[(&str, f64)] = &[
    ("Asfalto liso", 0.011),
    ("Hormigón liso", 0.012),
    ("Hormigón común", 0.013),
    ("Madera", 0.014),
    ("Ladrillo con mortero", 0.014),
    ("Arcilla vitrificada", 0.015),
    ("Fundición", 0.015),
    ("Chapa corrugada", 0.024),
    ("Mampostería de cascote", 0.024),
    ("Barbecho sin rastrojo", 0.05),
    ("Cultivo, rastrojo < 20 %", 0.06),
    ("Cultivo, rastrojo > 20 %", 0.17),
    ("Pastizal natural", 0.13),
    ("Pasto corto", 0.15),
    ("Pasto denso", 0.24),
    ("Pasto bermuda", 0.41),
    ("Bosque, sotobosque ralo", 0.40),
    ("Bosque, sotobosque denso", 0.80),
];

/// Almacenamiento en depresiones: superficie, mínimo y máximo (mm).
pub const DEPRESSION_STORAGE: &[(&str, f64, f64)] = &[
    ("Superficie impermeable", 0.05 * MM_PER_IN, 0.10 * MM_PER_IN),
    ("Césped", 0.10 * MM_PER_IN, 0.20 * MM_PER_IN),
    ("Pastura", 0.20 * MM_PER_IN, 0.20 * MM_PER_IN),
    ("Mantillo de bosque", 0.30 * MM_PER_IN, 0.30 * MM_PER_IN),
];
