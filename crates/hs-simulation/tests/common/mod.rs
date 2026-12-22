//! Proyecto mínimo para correr.

use hs_gis::{Crs, GeoTransform, Raster, write_geotiff};
use hs_model::Project;
use hs_model::hydrology::{Hyetograph, InfiltrationModel, MM_H, Material, Storm};
use hs_model::surface::*;
use hs_model::vector::{FeatureClass, Geometry, VectorLayer};
use uuid::Uuid;

pub const X0: f64 = 5_640_000.0;
pub const Y0: f64 = 6_170_000.0;

pub fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
    Geometry::Polygon {
        exterior: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
            .iter()
            .map(|p| [X0 + p[0], Y0 + p[1], 0.0])
            .collect(),
        holes: vec![],
    }
}

/// Plano de 80 × 40 m con 1 % al este, un edificio, césped al sur, salida por
/// el este y una tormenta de 30 mm en 10 min.
pub fn project(root: &std::path::Path) -> (Project, Uuid) {
    let crs = Crs::from_epsg(5347).unwrap();
    let src = root.join("dem_origen.tif");
    let data = (0..80 * 40)
        .map(|k| 50.0 - 0.01 * ((k % 80) as f32 + 0.5))
        .collect();
    let geo = GeoTransform::north_up(X0, Y0 + 40.0, 1.0);
    write_geotiff(
        &src,
        &Raster::new(80, 40, geo, Some(crs.clone()), data).unwrap(),
    )
    .unwrap();
    let mut p = Project::new("Prueba");
    let (terrain, _) = hs_terrain::import_raster(root, &src, "DEM", None).unwrap();
    let mut v = VectorLayer::new("Plano", crs.label(), crs.wkt.clone());
    v.push(
        FeatureClass::Building,
        String::new(),
        rect(30.0, 15.0, 40.0, 25.0),
        false,
    );
    v.push(
        FeatureClass::Street,
        String::new(),
        rect(0.0, 0.0, 80.0, 10.0),
        false,
    );
    let east = Geometry::LineString(vec![[X0 + 80.0, Y0, 0.0], [X0 + 80.0, Y0 + 40.0, 0.0]]);
    let line = v.push(FeatureClass::Boundary, String::new(), east, false);
    let material = |name: &str, manning_n, infiltration| Material {
        id: Uuid::new_v4(),
        name: name.into(),
        manning_n,
        depression_m: 0.001,
        infiltration,
        source: "prueba".into(),
    };
    p.materials = vec![
        material("Pavimento", 0.015, InfiltrationModel::Impervious),
        material(
            "Césped",
            0.05,
            InfiltrationModel::Constant {
                rate_m_s: 20.0 * MM_H,
            },
        ),
    ];
    p.storms = vec![Storm {
        id: Uuid::new_v4(),
        name: "T".into(),
        hyetograph: Hyetograph::new(vec![0.0, 600.0], vec![180.0 * MM_H]).unwrap(),
        description: String::new(),
    }];
    let id = Uuid::new_v4();
    p.surface_models.push(SurfaceModel {
        id,
        name: "Base".into(),
        terrain: terrain.id,
        cell_size: 2.0,
        domain: None,
        building_layers: vec![v.id],
        default_material: p.materials[0].id,
        zones: vec![MaterialZone {
            layer: v.id,
            class: FeatureClass::Street,
            material: p.materials[1].id,
        }],
        boundaries: vec![BoundaryLine {
            name: "Salida".into(),
            line: FeatureRef {
                layer: v.id,
                feature: line,
            },
            condition: BoundaryCondition::FreeFall,
        }],
        perimeter: None,
        storm: Some(p.storms[0].id),
        duration_s: 1500.0,
        output_every_s: 300.0,
        network: None,
        network_step_s: None,
        equations: Default::default(),
        coarsening: None,
        crests: vec![],
    });
    p.terrains.push(terrain);
    p.vectors.push(v);
    p.validate().unwrap();
    (p, id)
}
