use hs_gis::{Crs, GeoTransform, Raster, write_geotiff};
use hs_terrain::{TopoPoint, derive_from_points, derive_reprojected, import_raster, load_raster};

fn dem(path: &std::path::Path, crs: Option<Crs>) {
    let geo = GeoTransform::north_up(5_500_000.0, 6_170_100.0, 1.0);
    let data: Vec<f32> = (0..100 * 100)
        .map(|i| 10.0 + (i % 100) as f32 * 0.01)
        .collect();
    write_geotiff(path, &Raster::new(100, 100, geo, crs, data).unwrap()).unwrap();
}

#[test]
fn import_keeps_untouched_readonly_copy_and_detects_tampering() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("P.hsim");
    std::fs::create_dir_all(root.join("terrain")).unwrap();
    let src = d.path().join("mdt.tif");
    dem(&src, Some(Crs::from_epsg(5347).unwrap()));
    std::fs::write(
        d.path().join("mdt.tfw"),
        "1\n0\n0\n-1\n5500000.5\n6170099.5\n",
    )
    .unwrap();
    let original = std::fs::read(&src).unwrap();

    let (layer, r) = import_raster(&root, &src, "MDT", None).unwrap();
    assert!(layer.is_original());
    assert!(!layer.crs_assigned_by_user);
    assert_eq!((layer.width, layer.height), (100, 100));
    assert!(layer.warnings.is_empty(), "{:?}", layer.warnings);
    let copy = root.join(layer.source_copy.as_ref().unwrap());
    assert_eq!(std::fs::read(&copy).unwrap(), original, "copia literal");
    assert!(std::fs::metadata(&copy).unwrap().permissions().readonly());
    assert!(
        copy.with_extension("tfw").is_file(),
        "copia archivos auxiliares"
    );

    let back = load_raster(&root, &layer).unwrap();
    assert_eq!(back.data, r.data);

    // modificación externa del GeoTIFF de trabajo
    let work = root.join(&layer.raster_file);
    let mut bytes = std::fs::read(&work).unwrap();
    let n = bytes.len();
    bytes[n - 10] ^= 0xFF;
    std::fs::write(&work, bytes).unwrap();
    assert!(load_raster(&root, &layer).is_err());
}

#[test]
fn missing_crs_requires_explicit_choice() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("P.hsim");
    std::fs::create_dir_all(root.join("terrain")).unwrap();
    let src = d.path().join("sin_crs.tif");
    dem(&src, None);
    assert!(import_raster(&root, &src, "x", None).is_err());
    let (layer, _) = import_raster(&root, &src, "x", Some(Crs::from_epsg(5347).unwrap())).unwrap();
    assert!(layer.crs_assigned_by_user);
    assert!(layer.warnings[0].contains("asignado manualmente"));
    // CRS declarado + asignación ⇒ rechazado (se debe reproyectar)
    let src2 = d.path().join("con_crs.tif");
    dem(&src2, Some(Crs::from_epsg(5347).unwrap()));
    assert!(import_raster(&root, &src2, "y", Some(Crs::from_epsg(5348).unwrap())).is_err());
}

#[test]
fn reprojected_layer_records_lineage() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("P.hsim");
    std::fs::create_dir_all(root.join("terrain")).unwrap();
    let src = d.path().join("mdt.tif");
    dem(&src, Some(Crs::from_epsg(5347).unwrap()));
    let (parent, _) = import_raster(&root, &src, "MDT", None).unwrap();
    let (child, r) =
        derive_reprojected(&root, &parent, &Crs::from_epsg(32720).unwrap(), 1.0).unwrap();
    assert_eq!(child.derived_from, Some(parent.id));
    assert_eq!(child.operations.len(), 1);
    assert!(child.operations[0].describe().contains("Reproyección"));
    assert_eq!(r.crs.unwrap().epsg, Some(32720));
    // la capa madre no cambió
    load_raster(&root, &parent).unwrap();
}

#[test]
fn tin_reproduces_a_plane_and_respects_max_edge() {
    let crs = Crs::from_epsg(5347).unwrap();
    // grilla irregular de puntos sobre z = 5 + 0.1x + 0.05y, con un hueco grande
    let mut pts = Vec::new();
    for i in 0..30 {
        for j in 0..30 {
            let (x, y) = (
                i as f64 * 3.3 + (j % 3) as f64 * 0.7,
                j as f64 * 3.1 + (i % 2) as f64 * 0.4,
            );
            if (40.0..60.0).contains(&x) && (40.0..60.0).contains(&y) {
                continue;
            }
            pts.push(TopoPoint {
                x: 1000.0 + x,
                y: 2000.0 + y,
                z: 5.0 + 0.1 * x + 0.05 * y,
            });
        }
    }
    let (r, repeated) = hs_terrain::tin::rasterize(&pts, crs.clone(), 1.0, None).unwrap();
    assert_eq!(repeated, 0);
    let mut n = 0;
    for row in 0..r.height {
        for col in 0..r.width {
            if let Some(z) = r.get(col, row) {
                let (x, y) = r.geo.pixel_center(col as f64, row as f64);
                let exact = 5.0 + 0.1 * (x - 1000.0) + 0.05 * (y - 2000.0);
                assert!((z as f64 - exact).abs() < 1e-3, "{z} vs {exact}");
                n += 1;
            }
        }
    }
    assert!(n > 8000);
    let (limited, _) = hs_terrain::tin::rasterize(&pts, crs.clone(), 1.0, Some(6.0)).unwrap();
    // Un límite que no deja nada se rechaza.
    let square = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]];
    let square = square.map(|[x, y]| TopoPoint { x, y, z: 1.0 });
    assert!(hs_terrain::tin::rasterize(&square, crs, 1.0, Some(5.0)).is_err());
    let (gx, gy) = (1050.0, 2050.0); // centro del hueco
    let (px, py) = limited.geo.world_to_pixel(gx, gy);
    assert!(
        limited.get(px as usize, py as usize).is_none(),
        "no interpolar a través del hueco"
    );
    assert!(
        r.get(px as usize, py as usize).is_some(),
        "sin límite sí interpola"
    );
}

#[test]
fn points_file_to_terrain_layer() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("P.hsim");
    std::fs::create_dir_all(root.join("terrain")).unwrap();
    let f = d.path().join("relevamiento.csv");
    let mut s = String::from("PUNTO;X;Y;Z\n");
    for i in 0..10 {
        for j in 0..10 {
            s += &format!(
                "P{i}{j};{};{};{}\n",
                5_500_000 + i * 5,
                6_170_000 + j * 5,
                10.0 + i as f64 * 0.1
            );
        }
    }
    std::fs::write(&f, s).unwrap();
    let (layer, r) = derive_from_points(
        &root,
        &f,
        "Relevamiento",
        Crs::from_epsg(5347).unwrap(),
        1.0,
        Some(10.0),
    )
    .unwrap();
    assert!(layer.warnings[0].contains("TIN"));
    assert_eq!(r.width, 45);
    assert!(root.join(layer.source_copy.unwrap()).is_file());
}
