use glam::Vec3;
use hs_gis::{GeoTransform, Raster};
use hs_render::TerrainMesh;
use std::sync::Arc;

fn cone() -> Arc<Raster> {
    let n = 101;
    let geo = GeoTransform::north_up(1000.0, 2000.0 + n as f64, 1.0);
    let mut data = Vec::new();
    for r in 0..n {
        for c in 0..n {
            let (x, y) = geo.pixel_center(c as f64, r as f64);
            let d = ((x - 1050.5).powi(2) + (y - 2050.5).powi(2)).sqrt();
            data.push((100.0 + (30.0 - d * 0.5).max(0.0)) as f32);
        }
    }
    data[0] = f32::NAN;
    Arc::new(Raster::new(n, n, geo, None, data).unwrap())
}

#[test]
fn picks_heights() {
    let r = cone();
    let m = TerrainMesh::from_raster(&r, 2048);
    assert_eq!(m.step, 1);
    assert_eq!(m.size, [101, 101]);
    assert!(m.z(0, 0).is_nan());
    // rayo vertical sobre la cima
    let (wx, wy) = (1050.5, 2050.5);
    let origin = Vec3::new(
        (wx - m.origin_xy.0) as f32,
        (wy - m.origin_xy.1) as f32,
        500.0,
    );
    let hit = m.pick(origin, Vec3::new(0.0, 0.0, -1.0), 1.0).unwrap();
    let (_, _, z) = m.to_world(hit);
    assert!((z - 130.0).abs() < 0.6, "{z}");
    // con exageración la cota devuelta es la real
    let origin = Vec3::new(origin.x, origin.y, 5000.0);
    let hit = m.pick(origin, Vec3::new(0.0, 0.0, -1.0), 5.0).unwrap();
    assert!((m.to_world(hit).2 - 130.0).abs() < 0.6);
    // rasante, desde abajo de la cima: choca contra la ladera
    let hit = m
        .pick(Vec3::new(-80.0, 0.0, 10.0), Vec3::new(1.0, 0.0, 0.0), 1.0)
        .unwrap();
    assert!((hit.x + 40.0).abs() < 1.5, "{hit}");
    // hacia el cielo o por afuera, nada
    assert!(m.pick(origin, Vec3::new(0.0, 0.0, 1.0), 1.0).is_none());
    let outside = origin + Vec3::new(300.0, 0.0, 0.0);
    assert!(m.pick(outside, Vec3::new(0.0, 0.0, -1.0), 1.0).is_none());
}

#[test]
fn downsamples_large_rasters() {
    let r = cone();
    let m = TerrainMesh::from_raster(&r, 30);
    assert!(m.step >= 4);
    assert!(m.size[0] <= 30 && m.size[1] <= 30);
    let top = m.z(12, 12) as f64 + m.z_ref;
    assert_eq!(top as f32, r.data[48 * 101 + 48]);
}
