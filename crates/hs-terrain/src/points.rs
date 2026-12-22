//! Lectura de puntos topográficos en texto (X Y Z).
//!
//! Formatos aceptados: `X Y Z` o `ID X Y Z`, con una fila de encabezado
//! opcional. Separadores: punto y coma, tabulador, espacios o coma. Los
//! decimales van con punto o con coma, salvo si la coma separa las columnas.
//! Las líneas vacías y las que empiezan con `#` se ignoran. Cualquier otra
//! línea inválida es un error con su número de línea (no se descartan datos
//! silenciosamente).

use hs_core::{HsError, HsResult};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopoPoint {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

pub fn read_points(path: &Path) -> HsResult<Vec<TopoPoint>> {
    // Un identificador con eñes puede no venir en UTF-8: no importa.
    let bytes = std::fs::read(path)?;
    parse_points(&String::from_utf8_lossy(&bytes))
}

/// Columnas de una línea, con punto decimal.
fn split(line: &str) -> Vec<String> {
    let clean = |fields: Vec<&str>| -> Vec<String> {
        let fields = fields.iter().map(|f| f.trim()).filter(|f| !f.is_empty());
        fields.map(|f| f.replace(',', ".")).collect()
    };
    if line.contains(';') {
        return clean(line.split(';').collect());
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    let decimal =
        |w: &&str| w.matches(',').count() <= 1 && !w.starts_with(',') && !w.ends_with(',');
    if words.len() >= 3 && words.iter().all(decimal) {
        return clean(words);
    }
    clean(line.split([',', ' ', '\t']).collect())
}

/// Las tres coordenadas, si la línea las tiene.
fn coordinates(fields: &[String]) -> Option<[f64; 3]> {
    let n = fields.len();
    let id = fields.get(..n.checked_sub(3)?)?;
    // Más de una columna adelante, o una con decimales, no es un identificador:
    // sería tomar otra cosa por la cota.
    let numbers = id.iter().filter(|f| f.parse::<f64>().is_ok()).count();
    if numbers > 1 || (numbers == id.len() && id.iter().any(|f| f.contains('.'))) {
        return None;
    }
    let mut out = [0.0; 3];
    for (o, f) in out.iter_mut().zip(&fields[n - 3..]) {
        *o = f.parse().ok().filter(|v: &f64| v.is_finite())?;
    }
    Some(out)
}

pub fn parse_points(text: &str) -> HsResult<Vec<TopoPoint>> {
    // Marca de orden de bytes que agrega Excel.
    let text = text.trim_start_matches('\u{feff}');
    let mut out = Vec::new();
    let mut header_allowed = true;
    for (i, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let fields = split(l);
        match coordinates(&fields) {
            Some([x, y, z]) => out.push(TopoPoint { x, y, z }),
            // Un encabezado tiene algún nombre.
            None if header_allowed && fields.iter().any(|f| f.parse::<f64>().is_err()) => {}
            None => {
                return Err(HsError::InvalidInput(format!(
                    "línea {}: no se reconoce X Y Z ni ID X Y Z: '{l}'",
                    i + 1
                )));
            }
        }
        header_allowed = false;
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
    fn reads_decimal_commas() {
        let first = |t: &str| parse_points(t).unwrap()[0];
        let p = TopoPoint {
            x: 5500100.5,
            y: 6170200.25,
            z: 10.1,
        };
        for line in [
            "5500100,5;6170200,25;10,1",
            "7;5500100,5;6170200,25;10,1",
            "5500100,5\t6170200,25\t10,1",
            "P 7 5500100,5 6170200,25 10,1",
            "5500100.5, 6170200.25, 10.1",
            "\u{feff}5500100.5,6170200.25,10.1",
        ] {
            assert_eq!(first(&format!("{line}\n1 2 3\n4 5 6")), p, "{line}");
        }
    }

    #[test]
    fn rejects_columns_that_are_not_an_identifier() {
        // Intensidad después de la cota, o dos números delante.
        for line in ["100.5 200.5 10.1 37", "1 2 100.5 200.5 10.1", "1 2"] {
            let e = parse_points(&format!("{line}\n{line}\n{line}")).unwrap_err();
            assert!(e.to_string().contains("línea 1"), "{line}: {e}");
        }
    }

    #[test]
    fn rejects_bad_line_with_number() {
        let e = parse_points("1 2 3\n4 5 6\nx y\n7 8 9\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("línea 3"), "{e}");
    }
}
