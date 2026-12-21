//! Lectura de puntos topográficos en texto (X Y Z).
//!
//! Formatos aceptados: separadores coma, punto y coma, tabulador o espacios;
//! una fila de encabezado opcional; columnas opcionales de identificador
//! (`ID X Y Z` o `X Y Z`). Decimales con punto. Las líneas vacías y las que
//! empiezan con `#` se ignoran. Cualquier otra línea inválida es un error con
//! su número de línea (no se descartan datos silenciosamente).

use hs_core::{HsError, HsResult};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopoPoint {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

pub fn read_points(path: &Path) -> HsResult<Vec<TopoPoint>> {
    let text = std::fs::read_to_string(path)?;
    parse_points(&text)
}

pub fn parse_points(text: &str) -> HsResult<Vec<TopoPoint>> {
    let mut out = Vec::new();
    let mut header_allowed = true;
    for (i, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = l
            .split([',', ';', '\t', ' '])
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .collect();
        let nums: Vec<Option<f64>> = fields.iter().map(|f| f.parse::<f64>().ok()).collect();
        let parsed = match (fields.len(), nums.as_slice()) {
            (3, [Some(x), Some(y), Some(z)]) => Some((*x, *y, *z)),
            (n, rest) if n >= 4 => match &rest[n - 3..] {
                [Some(x), Some(y), Some(z)] => Some((*x, *y, *z)),
                _ => None,
            },
            _ => None,
        };
        match parsed {
            Some((x, y, z)) if x.is_finite() && y.is_finite() && z.is_finite() => {
                out.push(TopoPoint { x, y, z });
                header_allowed = false;
            }
            _ if header_allowed => header_allowed = false,
            _ => {
                return Err(HsError::InvalidInput(format!(
                    "línea {}: no se reconoce X Y Z: '{l}'",
                    i + 1
                )));
            }
        }
    }
    if out.len() < 3 {
        return Err(HsError::InvalidInput(format!(
            "se necesitan al menos 3 puntos (hay {})",
            out.len()
        )));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_layouts() {
        let a = parse_points("X,Y,Z\n1,2,3\n4,5,6\n7,8,9\n").unwrap();
        assert_eq!(a.len(), 3);
        let b = parse_points("P1 100.5 200.25 10.1\nP2\t101 201 10.2\nP3;102;202;10.3\n").unwrap();
        assert_eq!(
            b[2],
            TopoPoint {
                x: 102.0,
                y: 202.0,
                z: 10.3
            }
        );
    }

    #[test]
    fn rejects_bad_line_with_number() {
        let e = parse_points("1 2 3\n4 5 6\nx y\n7 8 9\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("línea 3"), "{e}");
    }
}
