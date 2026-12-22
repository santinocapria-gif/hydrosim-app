//! Informe en Markdown.

use crate::{Kind, MASS_LIMIT, Outcome, Table, largest, num, sci};
use std::fmt::Write;

fn table(o: &mut String, t: &Table) {
    let _ = writeln!(o, "**{}**\n", t.title);
    let _ = writeln!(o, "| {} |", t.header.join(" | "));
    let _ = writeln!(o, "|{}", "---|".repeat(t.header.len()));
    for r in &t.rows {
        let _ = writeln!(o, "| {} |", r.join(" | "));
    }
    o.push('\n');
}

fn verdict(o: &Outcome) -> &'static str {
    if o.passed() {
        "Cumple"
    } else {
        "**No cumple**"
    }
}

/// Lista de casos con su resultado, agrupada por tipo de comparación.
pub fn summary(all: &[Outcome]) -> String {
    let mut o = String::from("| Caso | Contra qué | Resultado |\n|---|---|---|\n");
    let mut sorted: Vec<&Outcome> = all.iter().collect();
    sorted.sort_by_key(|c| c.kind);
    for c in sorted {
        let _ = writeln!(
            o,
            "| [{}](#{}) | {} | {} |",
            c.title,
            c.id,
            c.kind.label(),
            verdict(c)
        );
    }
    o
}

/// Detalle de los casos. `charts`: carpeta de los gráficos relativa al informe.
pub fn details(all: &[Outcome], charts: &str) -> String {
    let mut o = String::new();
    for kind in [
        Kind::Exact,
        Kind::Laboratory,
        Kind::Field,
        Kind::Engines,
        Kind::Study,
    ] {
        let cases: Vec<&Outcome> = all.iter().filter(|c| c.kind == kind).collect();
        if cases.is_empty() {
            continue;
        }
        let _ = writeln!(o, "## {}\n", kind.label());
        for c in cases {
            let _ = writeln!(
                o,
                "<a id=\"{}\"></a>\n### {}\n\n{}\n",
                c.id, c.title, c.about
            );
            if !c.checks.is_empty() {
                o.push_str("| Criterio | Obtenido | Límite | |\n|---|---|---|---|\n");
                for k in &c.checks {
                    let ok = if k.ok { "Cumple" } else { "**No cumple**" };
                    let _ = writeln!(o, "| {} | {} | {} | {ok} |", k.what, k.value, k.limit);
                }
                o.push('\n');
            }
            for t in &c.tables {
                table(&mut o, t);
            }
            for (name, _) in &c.charts {
                let _ = writeln!(o, "![{}]({charts}/{name}.svg)\n", c.title);
            }
            for n in &c.notes {
                let _ = writeln!(o, "{n}\n");
            }
        }
    }
    o
}

/// Error de volumen de todas las corridas de superficie.
pub fn mass(all: &[Outcome]) -> String {
    let runs: Vec<f64> = all.iter().flat_map(|c| c.mass.iter().copied()).collect();
    let worst = largest(runs.iter().copied());
    format!(
        "En las {} corridas de la batería, el mayor error relativo de volumen de la superficie fue \
         {}. Un caso con más de {} no cumple.\n",
        num(runs.len() as f64, 0),
        sci(worst),
        sci(MASS_LIMIT)
    )
}

/// Reemplaza en `text` lo que está entre `<!-- nombre -->` y `<!-- /nombre -->`.
pub fn fill(text: &str, name: &str, body: &str) -> Option<String> {
    let (open, close) = (format!("<!-- {name} -->"), format!("<!-- /{name} -->"));
    let a = text.find(&open)? + open.len();
    let b = a + text[a..].find(&close)?;
    Some(format!(
        "{}\n{}\n{}",
        &text[..a],
        body.trim_end(),
        &text[b..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_keeps_the_text_around() {
        let t = "a\n<!-- x -->\nviejo\n<!-- /x -->\nb";
        let n = fill(t, "x", "nuevo\n").unwrap();
        assert_eq!(n, "a\n<!-- x -->\nnuevo\n<!-- /x -->\nb");
        assert_eq!(fill(&n, "x", "nuevo").unwrap(), n);
        assert_eq!(fill(t, "y", ""), None);
    }

    #[test]
    fn a_failed_check_shows_in_the_summary() {
        let mut c = Outcome::new("a", "Caso", Kind::Exact, "");
        c.at_most("error", 2.0, 1.0, 1, "m");
        assert!(summary(&[c]).contains("**No cumple**"));
        let mut c = Outcome::new("a", "Caso", Kind::Exact, "");
        c.at_most("error", f64::NAN, 1.0, 1, "m");
        assert!(!c.passed(), "un resultado inválido no puede cumplir");
    }
}
