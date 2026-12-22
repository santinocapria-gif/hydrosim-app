//! Campos numéricos que aceptan la coma decimal.

use eframe::egui::{DragValue, emath::Numeric};

/// Campo numérico. El de egui sólo entiende el punto: con «0,5» ignoraba lo
/// que seguía a la coma.
pub(crate) fn drag<N: Numeric>(v: &mut N) -> DragValue<'_> {
    DragValue::new(v).custom_parser(parse)
}

/// Un número con punto o con coma decimal. Con los dos a la vez no se sabe
/// cuál separa los miles: no se acepta.
fn parse(text: &str) -> Option<f64> {
    let s: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == '\u{2212}' { '-' } else { c })
        .collect();
    if s.contains(',') && s.contains('.') {
        return None;
    }
    s.replace(',', ".").parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Event, Key, Modifiers, RawInput};

    #[test]
    fn decimal_comma_and_point() {
        assert_eq!(parse("0,25"), Some(0.25));
        assert_eq!(parse("0.25"), Some(0.25));
        assert_eq!(parse(" \u{2212}1\u{202f}200,5 "), Some(-1200.5));
        assert_eq!(parse("1.200,5"), None);
        assert_eq!(parse("1,200,5"), None);
        assert_eq!(parse("m"), None);
    }

    /// Lo mismo que hace el usuario: entrar al campo, escribir y salir.
    #[test]
    fn typing_a_comma_in_the_field() {
        let ctx = egui::Context::default();
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut v = 1.0;
        let typed = "0,25".chars().map(|c| vec![Event::Text(c.into())]);
        for events in [vec![], vec![key(Key::Tab)], vec![]]
            .into_iter()
            .chain(typed)
            .chain([vec![key(Key::Enter)], vec![]])
        {
            let input = RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui.add(drag(&mut v).range(0.001..=1000.0));
            });
            // No se dibuja nada: egui exige descartar las texturas a mano.
            out.textures_delta.clear();
        }
        assert_eq!(v, 0.25);
    }
}
