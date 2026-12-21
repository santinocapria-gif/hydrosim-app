//! Genera un DEM sintético (datos ficticios, sólo para pruebas visuales y de
//! importación): pendiente suave, un canal, una depresión y manzanas elevadas.
//!
//! `cargo run -p hs-terrain --example dem_sintetico -- salida.tif`

use hs_gis::{Crs, GeoTransform, Raster, write_geotiff};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or("dem_sintetico.tif".into());
    let (w, h) = (600usize, 400usize);
    let geo = GeoTransform::north_up(5_500_000.0, 6_170_400.0, 1.0);
    let mut data = Vec::with_capacity(w * h);
    for r in 0..h {
        for c in 0..w {
            let (x, y) = (c as f64, (h - r) as f64);
            let mut z = 20.0 - 0.008 * x - 0.004 * y + 0.6 * (x / 70.0).sin() * (y / 55.0).cos();
            // canal sinuoso
            let cy = 200.0 + 40.0 * (x / 90.0).sin();
            let d = (y - cy).abs();
            if d < 6.0 {
                z -= 1.5 * (1.0 - (d / 6.0).powi(2));
            }
            // depresión
            let dd = ((x - 450.0).powi(2) + (y - 320.0).powi(2)).sqrt();
            if dd < 35.0 {
                z -= 1.2 * (1.0 - dd / 35.0);
            }
            // manzanas con edificios (bloques +6 m) separadas por calles
            let (bx, by) = (x % 60.0, y % 60.0);
            if y < 160.0
                && x > 60.0
                && bx > 12.0
                && bx < 48.0
                && by > 12.0
                && by < 48.0
                && ((x / 60.0) as i32 + (y / 60.0) as i32) % 2 == 0
            {
                z += 6.0;
            }
            data.push(z as f32);
        }
    }
    let r = Raster::new(w, h, geo, Some(Crs::from_epsg(5347).unwrap()), data).unwrap();
    write_geotiff(std::path::Path::new(&out), &r).unwrap();
    println!("escrito {out}");
}
