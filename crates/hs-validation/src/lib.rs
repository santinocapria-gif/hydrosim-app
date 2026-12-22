//! Batería de validación.
//!
//! Cada caso corre el motor y lo compara con algo que no depende de él: una
//! solución exacta, otros programas, un ensayo de laboratorio o una inundación
//! medida. El criterio de cada caso está escrito en el código, no se ajusta al
//! resultado: si no se cumple, el informe lo dice.

pub use hs_post::num;
pub mod blocks;
pub mod coupled;
pub mod data;
pub mod ea;
pub mod exact;
pub mod field;
pub mod lab;
pub mod model;
pub mod report;
pub mod series;
pub mod study;
pub mod svg;

use anyhow::Result;

/// Contra qué se compara. Sólo las tres primeras son validación; coincidir con
/// otro programa no prueba que los dos estén bien.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Exact,
    Laboratory,
    Field,
    Engines,
    Study,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Exact => "Solución exacta",
            Self::Laboratory => "Ensayo de laboratorio",
            Self::Field => "Inundación medida",
            Self::Engines => "Otros motores",
            Self::Study => "Estudio propio",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub what: String,
    pub value: String,
    pub limit: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    pub title: String,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    pub fn new(title: &str, header: &[&str]) -> Self {
        Self {
            title: title.into(),
            header: header.iter().map(|s| s.to_string()).collect(),
            rows: Vec::new(),
        }
    }
}

/// Error relativo de volumen admitido en la superficie: la tolerancia del
/// programa para una corrida sin red.
pub const MASS_LIMIT: f64 = 1e-8;

/// Resultado de un caso.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub id: &'static str,
    pub title: String,
    pub kind: Kind,
    /// Qué se simula y contra qué se compara.
    pub about: String,
    pub checks: Vec<Check>,
    pub tables: Vec<Table>,
    /// Nombre de archivo (sin extensión) y SVG.
    pub charts: Vec<(String, String)>,
    pub notes: Vec<String>,
    /// Error relativo de balance de volumen de la superficie, por corrida.
    pub mass: Vec<f64>,
    pub seconds: f64,
}

impl Outcome {
    pub fn new(id: &'static str, title: &str, kind: Kind, about: &str) -> Self {
        Self {
            id,
            title: title.into(),
            kind,
            about: about.split_whitespace().collect::<Vec<_>>().join(" "),
            checks: Vec::new(),
            tables: Vec::new(),
            charts: Vec::new(),
            notes: Vec::new(),
            mass: Vec::new(),
            seconds: 0.0,
        }
    }

    pub fn check(&mut self, what: &str, value: String, limit: String, ok: bool) {
        self.checks.push(Check {
            what: what.into(),
            value,
            limit,
            ok,
        });
    }

    /// Criterio `valor ≤ límite`.
    pub fn at_most(&mut self, what: &str, value: f64, limit: f64, decimals: usize, unit: &str) {
        self.check(
            what,
            format!("{} {unit}", num(value, decimals)).trim().into(),
            format!("≤ {} {unit}", num(limit, decimals)).trim().into(),
            value <= limit,
        );
    }

    pub fn note(&mut self, text: &str) {
        self.notes
            .push(text.split_whitespace().collect::<Vec<_>>().join(" "));
    }

    /// Cumple los criterios del caso y ninguna corrida crea ni pierde agua.
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|c| c.ok) && self.conserves()
    }

    pub fn conserves(&self) -> bool {
        largest(self.mass.iter().copied()) <= MASS_LIMIT
    }
}

/// El mayor valor. Un resultado inválido (NaN) se devuelve tal cual: con
/// `f64::max` pasaría por cumplido.
pub fn largest(v: impl IntoIterator<Item = f64>) -> f64 {
    v.into_iter().fold(0.0, |a: f64, b| {
        if a.is_nan() || b.is_nan() {
            f64::NAN
        } else {
            a.max(b)
        }
    })
}

/// Notación científica corta.
pub fn sci(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    format!("{v:.1e}").replace('.', ",")
}

pub struct Case {
    pub id: &'static str,
    pub run: fn() -> Result<Outcome>,
    /// Corre en la suite de tests; el resto tarda más o necesita descargas.
    pub quick: bool,
    /// Necesita los datos de `validation/external`.
    pub external: bool,
}

const fn case(id: &'static str, run: fn() -> Result<Outcome>, quick: bool, external: bool) -> Case {
    Case {
        id,
        run,
        quick,
        external,
    }
}

pub const CASES: &[Case] = &[
    case("reposo", exact::lake_at_rest, true, false),
    case("ritter", exact::ritter, true, false),
    case("stoker", exact::stoker, true, false),
    case("thacker", exact::thacker, true, false),
    case("macdonald", exact::macdonald, true, false),
    case("lomada", exact::bump, true, false),
    case("cordon", exact::curb, true, false),
    case("resalto-oblicuo", exact::oblique_jump, true, false),
    case("lamina", exact::thin_film, true, false),
    case("camara-calle", coupled::surcharge_onto_street, true, false),
    case("patio-conducto", coupled::yard_into_pipe, true, false),
    case("ida-vuelta", coupled::surcharge_and_return, true, false),
    case("rubinato", lab::rubinato, true, false),
    case("monai", lab::monai, false, true),
    case("merewether", field::merewether, false, true),
    case("ea1", ea::test1, true, false),
    case("ea2", ea::test2, true, false),
    case("ea4", ea::test4, false, false),
    case("ea5", ea::test5, false, false),
    case("inercial", ea::local_inertial, false, false),
    case("bloques", blocks::larger_cells, false, false),
    case("convergencia", study::convergence, false, false),
    case("sensibilidad", study::sensitivity, false, false),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invalid_value_is_not_hidden_by_the_largest() {
        assert_eq!(largest([1.0, 3.0, 2.0]), 3.0);
        assert!(largest([1.0, f64::NAN, 2.0]).is_nan());
        assert!(largest([f64::NAN]).is_nan());
    }

    #[test]
    fn a_run_that_loses_water_does_not_pass() {
        let mut o = Outcome::new("a", "Caso", Kind::Exact, "");
        o.mass.push(1e-14);
        assert!(o.passed());
        o.mass.push(1e-3);
        assert!(!o.passed());
        o.mass = vec![f64::NAN];
        assert!(!o.passed());
    }
}
