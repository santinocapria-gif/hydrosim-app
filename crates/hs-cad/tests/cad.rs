//! Lectura de DXF/DWG. Los dibujos de prueba se generan aquí (ficticios).

use std::collections::BTreeMap;
use std::f64::consts::PI;

use acadrust::entities::{Circle, EntityType, Insert, Line, LwPolyline, Polyline3D, Spline};
use acadrust::types::{Vector2, Vector3};
use acadrust::{BlockRecord, CadDocument, DwgWriter, DxfWriter, Layer};
use hs_cad::{ImportOptions, guess_class, read_cad, read_document, to_vector_layer};
use hs_model::vector::{FeatureClass, Geometry};
use hs_vector::algo::{length, signed_area};

fn on(layer: &str, mut e: EntityType) -> EntityType {
    e.common_mut().layer = layer.into();
    e
}

/// Dibujo de prueba: manzana con esquina redondeada, edificio en bloque
/// insertado dos veces (una rotada y escalada), cordón 3D, círculo, línea,
/// y una spline (no soportada).
fn sample_doc() -> CadDocument {
    let mut doc = CadDocument::new();
    doc.header.insertion_units = 6; // metros
    // En DWG las entidades refieren capas por handle: deben existir en la tabla.
    for name in ["MANZANA", "EDIFICIOS", "CORDON", "ARBOLES", "EJE"] {
        doc.layers.add(Layer::new(name)).unwrap();
    }

    // Manzana 100×50 con la esquina (100,50) redondeada con radio 10:
    // (0,0) (100,0) (100,40) —arco 90°→ (90,50) (0,50).
    let mut lw = LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(100.0, 0.0),
        Vector2::new(100.0, 40.0),
        Vector2::new(90.0, 50.0),
        Vector2::new(0.0, 50.0),
    ]);
    lw.vertices[2].bulge = (PI / 8.0).tan(); // 90° antihorario
    lw.is_closed = true;
    doc.add_entity(on("MANZANA", EntityType::LwPolyline(lw)))
        .unwrap();

    // Bloque "EDIF": cuadrado 10×10 en el origen, en capa 0 (hereda la del INSERT).
    let mut block = BlockRecord::new("EDIF");
    block.handle = doc.allocate_handle();
    let owner = block.handle;
    block.block_entity_handle = doc.allocate_handle();
    block.block_end_handle = doc.allocate_handle();
    doc.block_records.add(block).unwrap();
    let mut sq = LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(10.0, 0.0),
        Vector2::new(10.0, 10.0),
        Vector2::new(0.0, 10.0),
    ]);
    sq.is_closed = true;
    sq.common.owner_handle = owner;
    sq.common.layer = "0".into();
    doc.add_entity(EntityType::LwPolyline(sq)).unwrap();

    let ins = Insert::new("EDIF", Vector3::new(20.0, 10.0, 0.0));
    doc.add_entity(on("EDIFICIOS", EntityType::Insert(ins)))
        .unwrap();
    let mut ins2 = Insert::new("EDIF", Vector3::new(60.0, 10.0, 0.0)).with_uniform_scale(2.0);
    ins2.rotation = PI / 2.0;
    doc.add_entity(on("EDIFICIOS", EntityType::Insert(ins2)))
        .unwrap();

    let cordon = Polyline3D::from_points(vec![
        Vector3::new(0.0, -5.0, 10.0),
        Vector3::new(50.0, -5.0, 9.5),
        Vector3::new(100.0, -5.0, 9.0),
    ]);
    doc.add_entity(on("CORDON", EntityType::Polyline3D(cordon)))
        .unwrap();

    doc.add_entity(on(
        "ARBOLES",
        EntityType::Circle(Circle::from_coords(150.0, 25.0, 0.0, 3.0)),
    ))
    .unwrap();
    doc.add_entity(on(
        "EJE",
        EntityType::Line(Line::from_points(
            Vector3::new(0.0, -10.0, 0.0),
            Vector3::new(100.0, -10.0, 0.0),
        )),
    ))
    .unwrap();
    doc.add_entity(on(
        "EJE",
        EntityType::Spline(Spline::from_fit_points(vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 5.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        ])),
    ))
    .unwrap();
    doc
}

fn polygons_on<'a>(d: &'a hs_cad::CadDrawing, layer: &str) -> Vec<&'a Vec<[f64; 3]>> {
    d.entities
        .iter()
        .filter(|e| e.layer == layer)
        .filter_map(|e| match &e.geometry {
            Geometry::Polygon { exterior, .. } => Some(exterior),
            _ => None,
        })
        .collect()
}

fn check_sample(d: &hs_cad::CadDrawing) {
    // Manzana: 100×50 menos el cuarto de esquina (10² − π·10²/4).
    let m = polygons_on(d, "MANZANA");
    assert_eq!(m.len(), 1);
    let expected = 100.0 * 50.0 - (100.0 - PI * 100.0 / 4.0);
    let a = signed_area(m[0]);
    assert!((a - expected).abs() < 0.5, "área manzana {a} vs {expected}");
    // Todos los puntos del arco a radio 10 del centro (90,40).
    for v in m[0].iter().filter(|v| v[0] > 90.0 && v[1] > 40.0) {
        let r = (v[0] - 90.0).hypot(v[1] - 40.0);
        assert!((r - 10.0).abs() < 1e-6, "radio {r}");
    }

    // Edificios: dos inserciones, la segunda ×2 y rotada 90°.
    let mut e: Vec<f64> = polygons_on(d, "EDIFICIOS")
        .iter()
        .map(|r| signed_area(r))
        .collect();
    e.sort_by(f64::total_cmp);
    assert_eq!(e.len(), 2, "bloques explotados con la capa del INSERT");
    assert!(
        (e[0] - 100.0).abs() < 1e-6 && (e[1] - 400.0).abs() < 1e-6,
        "{e:?}"
    );
    let rotated = polygons_on(d, "EDIFICIOS")
        .into_iter()
        .find(|r| (signed_area(r) - 400.0).abs() < 1e-6)
        .unwrap();
    // Rotado 90° alrededor de (60,10): ocupa x∈[40,60], y∈[10,30].
    let xs: Vec<f64> = rotated.iter().map(|v| v[0]).collect();
    let ys: Vec<f64> = rotated.iter().map(|v| v[1]).collect();
    let (xmin, xmax) = (
        xs.iter().cloned().fold(f64::MAX, f64::min),
        xs.iter().cloned().fold(f64::MIN, f64::max),
    );
    let (ymin, ymax) = (
        ys.iter().cloned().fold(f64::MAX, f64::min),
        ys.iter().cloned().fold(f64::MIN, f64::max),
    );
    assert!(
        (xmin - 40.0).abs() < 1e-6 && (xmax - 60.0).abs() < 1e-6,
        "{xmin} {xmax}"
    );
    assert!(
        (ymin - 10.0).abs() < 1e-6 && (ymax - 30.0).abs() < 1e-6,
        "{ymin} {ymax}"
    );

    // Cordón 3D con Z.
    let c = d.entities.iter().find(|e| e.layer == "CORDON").unwrap();
    assert!(c.has_z);
    match &c.geometry {
        Geometry::LineString(v) => {
            assert_eq!(v.len(), 3);
            assert_eq!(v[1][2], 9.5);
            assert!((length(v) - 100.0).abs() < 1e-9);
        }
        g => panic!("{g:?}"),
    }

    // Círculo r=3 → polígono de área ≈ π·9.
    let t = polygons_on(d, "ARBOLES");
    assert!((signed_area(t[0]) - PI * 9.0).abs() < 0.1);

    // Spline omitida y reportada.
    assert_eq!(d.skipped.get("Spline"), Some(&1), "{:?}", d.skipped);
    assert_eq!(d.insunits, 6);
}

#[test]
fn reads_document_in_memory() {
    check_sample(&read_document(&sample_doc(), 0.001));
}

#[test]
fn dxf_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plano.dxf");
    DxfWriter::new(&sample_doc()).write_to_file(&p).unwrap();
    let d = read_cad(&p, 0.001).unwrap();
    assert!(d.format.starts_with("DXF"), "{}", d.format);
    check_sample(&d);
}

#[test]
fn dwg_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plano.dwg");
    DwgWriter::write_to_file(&p, &sample_doc()).unwrap();
    let d = read_cad(&p, 0.001).unwrap();
    assert!(d.format.starts_with("DWG"), "{}", d.format);

    check_sample(&d);
}

/// DXF R12 escrito a mano (independiente de acadrust): círculo con normal
/// (0,0,−1), centro OCS (5,0) → en planta el centro queda en x = −5.
#[test]
fn mirrored_circle_uses_ocs() {
    let dxf = "0\nSECTION\n2\nENTITIES\n0\nCIRCLE\n8\nC\n10\n5.0\n20\n0.0\n30\n0.0\n40\n1.0\n210\n0.0\n220\n0.0\n230\n-1.0\n0\nLWPOLYLINE\n8\nL\n90\n3\n70\n1\n10\n0.0\n20\n0.0\n10\n2.0\n20\n0.0\n10\n2.0\n20\n2.0\n210\n0.0\n220\n0.0\n230\n-1.0\n0\nENDSEC\n0\nEOF\n";
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("espejo.dxf");
    std::fs::write(&p, dxf).unwrap();
    let d = read_cad(&p, 0.0001).unwrap();
    let c = polygons_on(&d, "C");
    assert_eq!(c.len(), 1, "{:?}", d.skipped);
    let cx = c[0].iter().map(|v| v[0]).sum::<f64>() / c[0].len() as f64;
    assert!((cx + 5.0).abs() < 1e-3, "centro x {cx}");
    // La polilínea también se espeja: x ∈ [−2, 0].
    let l = polygons_on(&d, "L");
    assert!(
        l[0].iter().all(|v| v[0] <= 1e-9 && v[0] >= -2.0 - 1e-9),
        "{:?}",
        l[0]
    );
}

/// El punto base del bloque es el que cae en el punto de inserción. DXF escrito
/// a mano: un bloque dibujado lejos del origen, y otro que lo contiene.
#[test]
fn blocks_are_placed_by_their_base_point() {
    let block = |name: &str, base: [f64; 2], body: &str| {
        format!(
            "0\nBLOCK\n8\n0\n2\n{name}\n70\n0\n10\n{}\n20\n{}\n30\n0.0\n3\n{name}\n{body}0\nENDBLK\n8\n0\n",
            base[0], base[1]
        )
    };
    let insert = |name: &str, x: f64, y: f64, scale: f64| {
        format!(
            "0\nINSERT\n8\nI\n2\n{name}\n10\n{x}\n20\n{y}\n30\n0.0\n41\n{scale}\n42\n{scale}\n43\n{scale}\n"
        )
    };
    let line = "0\nLINE\n8\n0\n10\n1000.0\n20\n500.0\n30\n0.0\n11\n1010.0\n21\n500.0\n31\n0.0\n";
    let dxf = format!(
        "0\nSECTION\n2\nBLOCKS\n{}{}0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{}{}0\nENDSEC\n0\nEOF\n",
        block("CASA", [1000.0, 500.0], line),
        block("LOTE", [7.0, 0.0], &insert("CASA", 8.0, 0.0, 1.0)),
        insert("CASA", 20.0, 30.0, 2.0),
        insert("LOTE", 100.0, 100.0, 1.0),
    );
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("base.dxf");
    std::fs::write(&p, dxf).unwrap();
    let d = read_cad(&p, 0.01).unwrap();
    let ends: Vec<_> = d
        .entities
        .iter()
        .map(|e| match &e.geometry {
            Geometry::LineString(v) => [v[0][0], v[0][1], v[1][0], v[1][1]],
            g => panic!("{g:?}"),
        })
        .collect();
    assert_eq!(
        ends,
        [[20.0, 30.0, 40.0, 30.0], [101.0, 100.0, 111.0, 100.0]]
    );
}

#[test]
fn import_options_scale_and_exclude() {
    let d = read_document(&sample_doc(), 0.001);
    let mut classes = BTreeMap::new();
    for name in d.layers.keys() {
        classes.insert(name.clone(), Some(guess_class(name)));
    }
    classes.insert("ARBOLES".into(), None);
    let l = to_vector_layer(
        &d,
        "Plano",
        "EPSG:5347".into(),
        String::new(),
        &ImportOptions {
            scale: 0.001,
            layer_classes: classes,
        },
    );
    assert_eq!(l.count(FeatureClass::Building), 2);
    assert_eq!(l.count(FeatureClass::Breakline), 1);
    assert_eq!(l.count(FeatureClass::Unclassified), 2, "MANZANA y EJE");
    assert!(l.features.iter().all(|f| f.source_layer != "ARBOLES"));
    let b = l.bounds().unwrap();
    assert!(b[2] <= 0.101, "escala aplicada: {b:?}");
    assert!(l.import_report.iter().any(|r| r.contains("Spline")));
}

#[test]
fn class_guess() {
    assert_eq!(guess_class("A-EDIFICIOS"), FeatureClass::Building);
    assert_eq!(guess_class("Calles"), FeatureClass::Street);
    assert_eq!(guess_class("CANAL_PPAL"), FeatureClass::Channel);
    assert_eq!(guess_class("Cordón"), FeatureClass::Breakline);
    assert_eq!(guess_class("HID-RIO"), FeatureClass::Channel);
    assert_eq!(guess_class("BARRIO"), FeatureClass::Unclassified);
    assert_eq!(guess_class("xx"), FeatureClass::Unclassified);
}

#[test]
fn rejects_unknown_extension() {
    assert!(read_cad(std::path::Path::new("a.shp"), 0.01).is_err());
}

#[test]
fn source_copy_is_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("plano.dxf");
    DxfWriter::new(&sample_doc()).write_to_file(&src).unwrap();
    let root = dir.path().join("p.hsim");
    std::fs::create_dir_all(&root).unwrap();
    let rel = hs_cad::store_source(&root, "abc", &src).unwrap();
    assert_eq!(rel, "cad/source/abc/plano.dxf");
    let meta = std::fs::metadata(root.join(&rel)).unwrap();
    assert!(meta.permissions().readonly());
    assert_eq!(meta.len(), std::fs::metadata(&src).unwrap().len());
}

/// Planos reales traen LWPOLYLINE "cerradas" de 2 vértices (trazos): deben
/// importarse como líneas, no descartarse. Las de longitud nula sí se omiten.
#[test]
fn closed_polyline_without_area_becomes_line() {
    let mut doc = CadDocument::new();
    let mut seg = LwPolyline::from_points(vec![Vector2::new(0.0, 0.0), Vector2::new(0.0, 2.6)]);
    seg.is_closed = true;
    doc.add_entity(on("A", EntityType::LwPolyline(seg)))
        .unwrap();
    let mut collinear = LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(1.0, 0.0),
        Vector2::new(2.0, 0.0),
    ]);
    collinear.is_closed = true;
    doc.add_entity(on("A", EntityType::LwPolyline(collinear)))
        .unwrap();
    doc.add_entity(on(
        "A",
        EntityType::Line(Line::from_points(
            Vector3::new(5.0, 5.0, 0.0),
            Vector3::new(5.0, 5.0, 0.0),
        )),
    ))
    .unwrap();
    let d = read_document(&doc, 0.01);
    assert_eq!(d.entities.len(), 2, "{:?}", d.entities);
    assert!(
        d.entities
            .iter()
            .all(|e| matches!(e.geometry, Geometry::LineString(_)))
    );
    match &d.entities[0].geometry {
        Geometry::LineString(v) => assert!((length(v) - 2.6).abs() < 1e-12),
        _ => unreachable!(),
    }
    assert!(
        d.warnings.iter().any(|w| w.contains("1 Línea")),
        "{:?}",
        d.warnings
    );
}
