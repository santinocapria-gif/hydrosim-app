//! Genera un plano DXF o DWG sintético (datos ficticios) alineado con el DEM
//! de `hs-terrain/examples/dem_sintetico.rs` (EPSG:5347): edificios, eje del
//! canal y límite del dominio.
//!
//! `cargo run -p hs-cad --example plano_sintetico -- salida.dxf|salida.dwg`

use acadrust::entities::{EntityType, LwPolyline};
use acadrust::types::Vector2;
use acadrust::{CadDocument, DwgWriter, DxfWriter, Layer};

const X0: f64 = 5_500_000.0;
const Y0: f64 = 6_170_000.0;

fn poly(layer: &str, pts: &[(f64, f64)], closed: bool) -> EntityType {
    let mut p = LwPolyline::from_points(
        pts.iter()
            .map(|(x, y)| Vector2::new(X0 + x, Y0 + y))
            .collect(),
    );
    p.is_closed = closed;
    p.common.layer = layer.into();
    EntityType::LwPolyline(p)
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or("plano_sintetico.dxf".into());
    let mut doc = CadDocument::new();
    doc.header.insertion_units = 6;
    for l in ["EDIFICIOS", "CANAL_EJE", "LIMITE"] {
        doc.layers.add(Layer::new(l)).unwrap();
    }
    for i in 1..10 {
        for j in 0..2 {
            if (i + j) % 2 != 0 {
                continue;
            }
            let (x, y) = (60.0 * i as f64, 60.0 * j as f64);
            let r = [
                (x + 12.0, y + 12.0),
                (x + 48.0, y + 12.0),
                (x + 48.0, y + 48.0),
                (x + 12.0, y + 48.0),
            ];
            doc.add_entity(poly("EDIFICIOS", &r, true)).unwrap();
        }
    }
    let eje: Vec<(f64, f64)> = (0..=60)
        .map(|k| {
            let x = k as f64 * 10.0;
            (x, 200.0 + 40.0 * (x / 90.0).sin())
        })
        .collect();
    doc.add_entity(poly("CANAL_EJE", &eje, false)).unwrap();
    let lim = [(2.0, 2.0), (598.0, 2.0), (598.0, 398.0), (2.0, 398.0)];
    doc.add_entity(poly("LIMITE", &lim, true)).unwrap();
    if out.to_lowercase().ends_with(".dwg") {
        DwgWriter::write_to_file(&out, &doc).unwrap();
    } else {
        DxfWriter::new(&doc).write_to_file(&out).unwrap();
    }
    println!("escrito {out}");
}
