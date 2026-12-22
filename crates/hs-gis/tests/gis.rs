use hs_gis::{
    ARGENTINA_CRS, Crs, CrsKind, GeoTransform, Raster, RasterWarning, read_raster, reproject,
    write_geotiff,
};

#[test]
fn argentina_crs_list_matches_proj_db() {
    for (code, expected) in ARGENTINA_CRS {
        let c = Crs::from_epsg(*code).unwrap_or_else(|e| panic!("EPSG:{code}: {e}"));
        assert_eq!(c.epsg, Some(*code as i32));
        let base = expected.split(" (").next().unwrap();
        assert!(
            c.name.starts_with(base),
            "EPSG:{code}: '{}' vs '{expected}'",
            c.name
        );
    }
}

#[test]
fn crs_metadata() {
    let p = Crs::from_user_input("EPSG:5347").unwrap();
    assert_eq!(p.kind, CrsKind::Projected);
    assert!(p.is_metric_projected());
    let g = Crs::from_epsg(4326).unwrap();
    assert_eq!(g.kind, CrsKind::Geographic);
    assert!(!g.is_metric_projected());
    // persistido por WKT y reconstruido
    let back = Crs::from_user_input(&p.wkt).unwrap();
    assert_eq!(back.name, p.name);
    assert!(Crs::from_user_input("no es un crs").is_err());
}

#[test]
fn posgar2007_faja5_central_meridian() {
    let a = Crs::from_epsg(5347).unwrap();
    // Geográficas del mismo datum (POSGAR 2007): sin transformación de datum.
    let b = Crs::from_epsg(5340).unwrap();
    let (mut x, mut y) = (vec![5_500_000.0], vec![6_170_000.0]);
    hs_gis::crs::transform(&a, &b, &mut x, &mut y).unwrap();
    // falso este 5 500 000 en faja 5 ⇒ meridiano central −60°
    assert!((x[0] + 60.0).abs() < 1e-6, "{}", x[0]);
    assert!(y[0] < -34.0 && y[0] > -35.0);
}

fn plane(crs: Option<Crs>) -> Raster {
    // plano z = 10 + 0.01·x_local − 0.02·y_local, celdas de 1 m, con un hueco
    let (w, h) = (200, 150);
    let geo = GeoTransform::north_up(5_500_000.0, 6_170_150.0, 1.0);
    let mut data = Vec::with_capacity(w * h);
    for r in 0..h {
        for c in 0..w {
            let (x, y) = geo.pixel_center(c as f64, r as f64);
            data.push((10.0 + 0.01 * (x - 5_500_000.0) - 0.02 * (y - 6_170_000.0)) as f32);
        }
    }
    data[75 * w + 100] = f32::NAN;
    Raster::new(w, h, geo, crs, data).unwrap()
}

#[test]
fn geotiff_roundtrip_preserves_values_crs_and_nodata() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("dem.tif");
    let r = plane(Some(Crs::from_epsg(5347).unwrap()));
    write_geotiff(&p, &r).unwrap();
    let (back, declared) = read_raster(&p).unwrap();
    assert!(declared);
    assert_eq!((back.width, back.height), (r.width, r.height));
    assert_eq!(back.geo, r.geo);
    assert_eq!(back.crs.as_ref().unwrap().epsg, Some(5347));
    assert!(back.get(100, 75).is_none(), "NoData debe volver como NaN");
    for (a, b) in r.data.iter().zip(&back.data) {
        assert!((a.is_nan() && b.is_nan()) || a == b);
    }
    assert!(
        back.diagnose(declared).is_empty(),
        "{:?}",
        back.diagnose(declared)
    );
}

#[test]
fn diagnose_missing_crs_and_units() {
    let r = plane(None);
    let w = r.diagnose(false);
    assert!(w.contains(&RasterWarning::MissingCrs));
    assert!(w.contains(&RasterWarning::NoDataUndeclared));
    let mut g = plane(Some(Crs::from_epsg(4326).unwrap()));
    g.data[0] = 12_000.0;
    let w = g.diagnose(true);
    assert!(w.contains(&RasterWarning::GeographicCrs));
    assert!(
        w.iter()
            .any(|x| matches!(x, RasterWarning::ImplausibleElevations { .. }))
    );
}

#[test]
fn bilinear_is_exact_on_a_plane_and_refuses_nodata() {
    let r = plane(None);
    let z = r.sample_bilinear(5_500_050.25, 6_170_040.75).unwrap();
    let exact = 10.0 + 0.01 * 50.25 - 0.02 * 40.75;
    assert!((z - exact).abs() < 1e-4, "{z} vs {exact}");
    // vecino del hueco (col 100, fila 75): centro x=…100.5, y=…74.5
    assert!(r.sample_bilinear(5_500_100.7, 6_170_074.3).is_none());
}

#[test]
fn reprojection_between_posgar_zones_preserves_elevation() {
    let src = plane(Some(Crs::from_epsg(5347).unwrap()));
    let dst_crs = Crs::from_epsg(5348).unwrap(); // faja 6
    let out = reproject(&src, &dst_crs, Some(1.0)).unwrap();
    assert_eq!(out.crs.as_ref().unwrap().epsg, Some(5348));
    // Comparar contra el plano evaluado en las coordenadas de origen.
    let mut checked = 0;
    for row in (0..out.height).step_by(7) {
        for col in (0..out.width).step_by(7) {
            let Some(z) = out.get(col, row) else { continue };
            let (x, y) = out.geo.pixel_center(col as f64, row as f64);
            let (mut xs, mut ys) = (vec![x], vec![y]);
            hs_gis::crs::transform(&dst_crs, src.crs.as_ref().unwrap(), &mut xs, &mut ys).unwrap();
            // A menos de 1 celda del borde el muestreo se recorta al borde
            // (no se extrapola la pendiente): se excluye de la comparación exacta.
            let (sx, sy) = src.geo.world_to_pixel(xs[0], ys[0]);
            if sx < 1.0 || sy < 1.0 || sx > src.width as f64 - 1.0 || sy > src.height as f64 - 1.0 {
                continue;
            }
            let exact = 10.0 + 0.01 * (xs[0] - 5_500_000.0) - 0.02 * (ys[0] - 6_170_000.0);
            assert!(
                (z as f64 - exact).abs() < 1e-3,
                "({col},{row}) {z} vs {exact}"
            );
            checked += 1;
        }
    }
    assert!(checked > 200);
    let s = out.stats();
    assert!(
        s.nodata > 0,
        "las esquinas fuera del origen deben ser NoData"
    );
}

/// Un DEM en centímetros enteros, con las filas de sur a norte.
#[test]
fn reads_scaled_and_south_up_rasters() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("cm.tif");
    let driver = gdal::DriverManager::get_driver_by_name("GTiff").unwrap();
    let mut ds = driver
        .create_with_band_type::<i32, _>(&path, 3, 2, 1)
        .unwrap();
    ds.set_geo_transform(&[100.0, 1.0, 0.0, 50.0, 0.0, 1.0])
        .unwrap();
    let mut band = ds.rasterband(1).unwrap();
    band.set_no_data_value(Some(-1.0)).unwrap();
    band.set_scale(0.01).unwrap();
    band.set_offset(10.0).unwrap();
    let mut cm = gdal::raster::Buffer::new((3, 2), vec![100, 200, 300, 400, -1, 600]);
    band.write((0, 0), (3, 2), &mut cm).unwrap();
    drop(band);
    ds.close().unwrap();
    let (r, declared) = read_raster(&path).unwrap();
    assert!(declared);
    assert_eq!(r.bounds(), (100.0, 50.0, 103.0, 52.0));
    assert!(r.geo.dy < 0.0);
    let at = |x, y| r.sample_bilinear(x, y);
    assert_eq!(at(100.5, 50.5), Some(11.0));
    assert_eq!(r.get(0, 0), Some(14.0));
    assert_eq!(r.get(1, 0), None);
    assert_eq!(r.get(2, 0), Some(16.0));
}
