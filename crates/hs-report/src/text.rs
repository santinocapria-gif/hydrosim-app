//! Datos del modelo en palabras.

use chrono::{DateTime, Utc};
use hs_model::hydrology::{InfiltrationModel, MM_H};
use hs_model::surface::{BoundaryCondition, TimeSeries};
use hs_post::num;

pub fn date(t: DateTime<Utc>) -> String {
    t.format("%d/%m/%Y %H:%M UTC").to_string()
}

pub fn duration(s: f64) -> String {
    if s.is_nan() {
        return "—".into();
    }
    // Lo que redondeado sigue siendo menos de un minuto.
    if s < 59.95 {
        return format!("{} s", num(s, 1));
    }
    let m = (s / 60.0).round() as u64;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

pub fn volume(m3: f64) -> String {
    let d = if m3.abs() < 100.0 { 1 } else { 0 };
    format!("{} m³", num(m3, d))
}

/// Notación científica legible: 3,2 × 10⁻¹².
pub fn scientific(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return num(v, 0);
    }
    let text = format!("{v:.1e}");
    let (m, e) = text.split_once('e').unwrap_or((&text, "0"));
    let e: String = e
        .chars()
        .map(|c| match c {
            '-' => '⁻',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            c => char::from_u32('⁰' as u32 + c.to_digit(10).unwrap_or(0)).unwrap_or(c),
        })
        .collect();
    format!("{} × 10{e}", m.replace('.', ",").replace('-', "−"))
}

/// Une frases con un punto, sin duplicarlo.
pub fn sentence(parts: &[String]) -> String {
    parts
        .iter()
        .map(|p| p.trim().trim_end_matches('.'))
        .filter(|p| !p.is_empty())
        .map(|p| format!("{p}."))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn infiltration(i: &InfiltrationModel) -> String {
    let mm_h = |v: f64| num(v / MM_H, 1);
    match *i {
        InfiltrationModel::Impervious => "Impermeable".into(),
        InfiltrationModel::Constant { rate_m_s } => format!("Constante, {} mm/h", mm_h(rate_m_s)),
        InfiltrationModel::Horton {
            f0_m_s,
            fmin_m_s,
            decay_1_s,
            max_total_m,
            ..
        } => {
            let max = max_total_m.map_or(String::new(), |m| {
                format!(", hasta {} mm", num(1000.0 * m, 1))
            });
            format!(
                "Horton, de {} a {} mm/h, k = {} 1/h{max}",
                mm_h(f0_m_s),
                mm_h(fmin_m_s),
                num(3600.0 * decay_1_s, 2)
            )
        }
        InfiltrationModel::GreenAmpt {
            suction_m,
            ks_m_s,
            deficit,
        } => format!(
            "Green-Ampt, ψ = {} mm, Ks = {} mm/h, déficit {}",
            num(1000.0 * suction_m, 0),
            mm_h(ks_m_s),
            num(deficit, 2)
        ),
        InfiltrationModel::CurveNumber { cn, .. } => {
            format!("Número de Curva, CN = {}", num(cn, 0))
        }
    }
}

fn series(s: &TimeSeries, unit: &str, decimals: usize) -> String {
    if s.points.len() == 1 {
        format!("{} {unit}, constante", num(s.points[0].1, decimals))
    } else {
        format!(
            "variable en {} puntos, máximo {} {unit}",
            s.points.len(),
            num(s.max(), decimals)
        )
    }
}

/// Parámetros de un borde.
pub fn detail(c: &BoundaryCondition) -> String {
    match c {
        BoundaryCondition::FreeFall => "Régimen crítico en el borde".into(),
        BoundaryCondition::NormalDepth { slope } => {
            format!("Pendiente {} %", num(100.0 * slope, 3))
        }
        BoundaryCondition::Discharge(q) => series(q, "m³/s", 3),
        BoundaryCondition::Stage(h) => series(h, "m (cota)", 2),
        BoundaryCondition::Rating(r) => format!(
            "{} puntos, hasta {} m³/s a cota {} m",
            r.points.len(),
            num(r.points.last().map_or(f64::NAN, |p| p.1), 2),
            num(r.top(), 2)
        ),
    }
}

pub fn condition(c: &BoundaryCondition) -> String {
    format!("{}. {}", c.label(), detail(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantities_read_naturally() {
        assert_eq!(duration(45.04), "45,0 s");
        assert_eq!(duration(59.97), "1 min");
        assert_eq!(duration(5400.0), "1 h 30 min");
        assert_eq!(duration(7200.0), "2 h");
        // No "59 min 60 s" ni "0 h 60 min".
        assert_eq!(duration(3599.9), "1 h");
        assert_eq!(scientific(-3.21e-12), "−3,2 × 10⁻¹²");
        assert_eq!(scientific(4.5e-7), "4,5 × 10⁻⁷");
        assert_eq!(scientific(0.0), "0");
        assert_eq!(sentence(&["a.".into(), String::new(), "b".into()]), "a. b.");
    }
}
