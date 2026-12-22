//! `hs-post`: consultas sobre corridas terminadas. Sólo lee resultados.

pub mod chart;
pub mod compare;
pub mod csv;
pub mod hazard;
pub mod line;
pub mod map;

pub use compare::{Comparison, compare};
pub use hazard::{Affected, Hazard, affected_buildings, hazard_map};
pub use line::{Profile, When, discharge, profile, profile_at, sections};
pub use map::Section;

/// Número para leer, con coma decimal y signo menos tipográfico.
pub fn num(v: f64, decimals: usize) -> String {
    if v.is_nan() {
        return "—".into();
    }
    let s = format!("{v:.decimals$}").replace('.', ",");
    // Sin "−0,00".
    if s.starts_with('-') && !s.contains(|c: char| ('1'..='9').contains(&c)) {
        s[1..].into()
    } else {
        s.replace('-', "−")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_use_a_comma_and_no_negative_zero() {
        assert_eq!(super::num(1.25, 1), "1,2");
        assert_eq!(super::num(-0.001, 2), "0,00");
        assert_eq!(super::num(-1.5, 1), "−1,5");
        assert_eq!(super::num(f64::NAN, 1), "—");
    }
}
