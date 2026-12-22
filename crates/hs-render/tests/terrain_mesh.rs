use glam::Vec3;
use hs_gis::{GeoTransform, Raster};
use hs_render::TerrainMesh;

fn cone() -> Raster {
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
    Raster::new(n, n, geo, None, data).unwrap()
}

#[test]
fn mesh_skips_nodata_and_picks_heights() {
    let r = cone();
    let m = TerrainMesh::from_raster(&r, 2048);
    assert_eq!(m.step, 1);
    assert_eq!(m.vertices.len(), 101 * 101);
    // 2 triángulos por celda menos los que tocan el vértice NoData (1 en la esquina)
    assert_eq!(m.indices.len() / 3, 100 * 100 * 2 - 1);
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
}

#[test]
fn downsamples_large_rasters() {
    let r = cone();
    let m = TerrainMesh::from_raster(&r, 30);
    assert!(m.step >= 4);
    assert!(m.vertices.len() <= 30 * 30);
}
