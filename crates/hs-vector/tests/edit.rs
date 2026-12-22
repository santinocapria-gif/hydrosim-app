use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
use hs_vector::edit::History;
use hs_vector::snap::{SnapExclude, SnapKind, snap};
use hs_vector::validate::{Issue, validate};

fn square(x: f64, y: f64, s: f64) -> Geometry {
    Geometry::Polygon {
        exterior: vec![
            [x, y, 0.0],
            [x + s, y, 0.0],
            [x + s, y + s, 0.0],
            [x, y + s, 0.0],
        ],
        holes: vec![],
    }
}

fn layer() -> VectorLayer {
    VectorLayer::new("L", "EPSG:5347".into(), String::new())
}

#[test]
fn snap_prefers_vertex_over_edge() {
    let mut l = layer();
    let id = l.push(
        FeatureClass::Building,
        String::new(),
        square(0.0, 0.0, 10.0),
        false,
    );
    // Cerca del vértice (10,0) y de la arista inferior: gana el vértice.
    let s = snap(&[&l], [9.6, 0.2], 0.5, None).unwrap();
    assert_eq!(
        (s.kind, s.feature, s.index, s.point),
        (SnapKind::Vertex, id, 1, [10.0, 0.0])
    );
    // Sobre la arista lejos de vértices.
    let s = snap(&[&l], [5.0, 0.3], 0.5, None).unwrap();
    assert_eq!(s.kind, SnapKind::Edge);
    assert!((s.point[0] - 5.0).abs() < 1e-12 && s.point[1].abs() < 1e-12);
    // Fuera de tolerancia.
    assert!(snap(&[&l], [5.0, 5.0], 0.5, None).is_none());
    // Excluir el vértice arrastrado: no se referencia a sí mismo.
    let ex = SnapExclude {
        layer: 0,
        feature: id,
        vertex: 1,
    };
    let s = snap(&[&l], [10.0, 0.0], 0.5, Some(ex));
    assert!(s.is_none(), "{s:?}");
    // Los identificadores se repiten entre capas: la otra sigue atrayendo.
    let s = snap(&[&l, &l.clone()], [10.0, 0.0], 0.5, Some(ex)).unwrap();
    assert_eq!((s.kind, s.point), (SnapKind::Vertex, [10.0, 0.0]));
}

#[test]
fn undo_redo_restores_exact_state() {
    let mut layers = vec![layer()];
    let mut h = History::default();
    let original = layers[0].clone();

    let a = h.add(
        &mut layers[0],
        FeatureClass::Building,
        square(0.0, 0.0, 10.0),
        "Dibujar polígono",
    );
    let b = h.add(
        &mut layers[0],
        FeatureClass::Street,
        square(20.0, 0.0, 5.0),
        "Dibujar polígono",
    );
    let after_add = layers[0].clone();
    assert!(h.move_vertex(&mut layers[0], a, 2, [12.0, 11.0]));
    assert!(h.insert_vertex(&mut layers[0], a, 0, [5.0, -1.0]));
    h.set_class(&mut layers[0], &[a, b], FeatureClass::Channel);
    assert_eq!(h.delete(&mut layers[0], &[a]), 1);
    let final_state = layers[0].clone();
    assert!(layers[0].feature(a).is_none());

    for _ in 0..4 {
        h.undo(&mut layers).unwrap();
    }
    assert_eq!(layers[0], after_add);
    h.undo(&mut layers).unwrap();
    h.undo(&mut layers).unwrap();
    assert_eq!(layers[0].features, original.features);
    assert!(!h.can_undo());

    for _ in 0..6 {
        h.redo(&mut layers).unwrap();
    }
    assert_eq!(layers[0], final_state);
    assert!(!h.can_redo());
}

#[test]
fn new_edit_clears_redo_and_noop_is_not_recorded() {
    let mut layers = vec![layer()];
    let mut h = History::default();
    let a = h.add(
        &mut layers[0],
        FeatureClass::Building,
        square(0.0, 0.0, 1.0),
        "x",
    );
    assert!(
        !h.move_vertex(&mut layers[0], a, 0, [0.0, 0.0]),
        "sin cambio"
    );
    h.undo(&mut layers);
    assert!(h.can_redo());
    h.add(
        &mut layers[0],
        FeatureClass::Building,
        square(5.0, 0.0, 1.0),
        "y",
    );
    assert!(!h.can_redo());
}

#[test]
fn deleted_feature_returns_to_its_position() {
    let mut layers = vec![layer()];
    let mut h = History::default();
    let ids: Vec<u64> = (0..3)
        .map(|i| {
            h.add(
                &mut layers[0],
                FeatureClass::Building,
                square(i as f64 * 3.0, 0.0, 1.0),
                "x",
            )
        })
        .collect();
    h.delete(&mut layers[0], &[ids[1]]);
    h.undo(&mut layers);
    let order: Vec<u64> = layers[0].features.iter().map(|f| f.id).collect();
    assert_eq!(order, ids);
}

#[test]
fn validation_flags_bad_polygons() {
    assert!(validate(&square(0.0, 0.0, 1.0)).is_empty());
    let bow = Geometry::Polygon {
        exterior: vec![
            [0.0, 0.0, 0.0],
            [2.0, 2.0, 0.0],
            [2.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
        ],
        holes: vec![],
    };
    assert!(
        validate(&bow)
            .iter()
            .any(|i| matches!(i, Issue::SelfIntersection { .. }))
    );
    let flat = Geometry::Polygon {
        exterior: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
        holes: vec![],
    };
    assert!(validate(&flat).contains(&Issue::ZeroArea));
    let short = Geometry::LineString(vec![[0.0, 0.0, 0.0]]);
    assert!(matches!(validate(&short)[0], Issue::TooFewVertices { .. }));
}

/// Quitar una capa olvida sólo sus ediciones.
#[test]
fn forgetting_a_layer_keeps_the_others_undoable() {
    let layer = || VectorLayer::new("L", "".into(), "".into());
    let mut layers = [layer(), layer()];
    let mut h = History::default();
    let line = || Geometry::LineString(vec![[0.0; 3], [1.0, 0.0, 0.0]]);
    for l in &mut layers {
        h.add(l, FeatureClass::Street, line(), "Dibujar línea");
    }
    h.forget(&layers[1].id.to_string());
    assert!(h.undo(&mut layers).is_some());
    assert!(layers[0].features.is_empty() && layers[1].features.len() == 1);
    assert!(!h.can_undo());
}
