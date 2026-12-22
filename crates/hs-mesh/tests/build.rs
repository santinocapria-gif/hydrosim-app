use hs_gis::{Crs, GeoTransform, Raster};
use hs_mesh::{Coarsen, MeshInput, Side, build};
use hs_model::vector::Geometry;

/// 20 × 10 píxeles de 1 m, cota = x + 100·y relativa a la esquina sudoeste.
fn dem() -> Raster {
    let geo = GeoTransform::north_up(5_000_000.0, 6_000_010.0, 1.0);
    let data = (0..200)
        .map(|k| ((k % 20) as f32 + 0.5) + 100.0 * (9.5 - (k / 20) as f32))
        .collect();
    Raster::new(20, 10, geo, Some(Crs::from_epsg(5347).unwrap()), data).unwrap()
}

fn ring(v: &[[f64; 2]]) -> Vec<[f64; 3]> {
    v.iter()
        .map(|p| [5_000_000.0 + p[0], 6_000_000.0 + p[1], 0.0])
        .collect()
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Geometry {
    Geometry::Polygon {
        exterior: ring(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1]]),
        holes: vec![],
    }
}

fn input(dem: &Raster, cell_size: f64) -> MeshInput<'_> {
    MeshInput {
        dem,
        cell_size,
        domain: None,
        buildings: vec![],
        manning: vec![0.03, 0.1],
        default_material: 0,
        zones: vec![],
        boundaries: vec![],
        perimeter: false,
        coarsen: None,
    }
}

#[test]
fn averages_terrain_inside_each_cell() {
    let d = dem();
    let (g, r) = build(&input(&d, 2.0)).unwrap();
    assert_eq!((g.nx, g.ny, r.active), (10, 5, 50));
    for c in 0..g.len() {
        let [x, y] = g.center(c);
        let exact = x - 5_000_000.0 + 100.0 * (y - 6_000_000.0);
        assert!((g.z[c] - exact).abs() < 1e-3, "{c}: {} {exact}", g.z[c]);
    }
}

#[test]
fn missing_terrain_is_left_out_not_invented() {
    let mut d = dem();
    for v in &mut d.data[0..3] {
        *v = f32::NAN;
    }
    let (g, r) = build(&input(&d, 1.0)).unwrap();
    assert!(r.no_terrain >= 3);
    assert!(!g.active[0] && !g.active[2] && g.active[10]);
}

#[test]
fn domain_polygon_crops_the_mesh() {
    let d = dem();
    let mut m = input(&d, 1.0);
    let dom = Geometry::Polygon {
        exterior: ring(&[[4.2, 2.0], [12.0, 2.0], [12.0, 8.0], [4.2, 8.0]]),
        holes: vec![ring(&[[6.0, 4.0], [8.0, 4.0], [8.0, 6.0], [6.0, 6.0]])],
    };
    m.domain = Some(&dom);
    let (g, r) = build(&m).unwrap();
    assert_eq!(g.origin, [5_000_004.0, 6_000_008.0]);
    assert_eq!((g.nx, g.ny), (8, 6));
    assert_eq!(r.active, 8 * 6 - 4);
}

/// Los techos conservan el volumen de lluvia: la suma de factores por área
/// es el área total, edificios incluidos.
#[test]
fn buildings_block_cells_and_shed_their_rain() {
    let d = dem();
    let mut m = input(&d, 1.0);
    // Ocupa de lleno 3 × 2 celdas y de otra columna sólo un 30 %.
    let b = rect(5.0, 4.0, 8.3, 6.0);
    let tiny = rect(15.1, 2.1, 15.4, 2.4);
    m.buildings = vec![&b, &tiny];
    m.perimeter = true;
    let (g, r) = build(&m).unwrap();
    assert_eq!((r.blocked, r.active, r.lost_buildings), (6, 194, 1));
    let caught: f64 = (0..g.len())
        .filter(|c| g.active[*c])
        .map(|c| g.rain_factor[c])
        .sum();
    assert!((caught - 200.0).abs() < 1e-12);
    // Las fachadas no son contorno: sólo las 60 caras exteriores.
    assert_eq!(r.faces, vec![60]);
}

#[test]
fn later_zones_override_earlier_ones() {
    let d = dem();
    let mut m = input(&d, 1.0);
    m.manning = vec![0.03, 0.1, 0.2];
    let (a, b) = (rect(0.0, 0.0, 10.0, 10.0), rect(5.0, 0.0, 15.0, 10.0));
    m.zones = vec![(vec![&a], 1), (vec![&b], 2)];
    let (g, _) = build(&m).unwrap();
    assert_eq!([g.material[2], g.material[7], g.material[17]], [1, 2, 0]);
    assert_eq!(
        [g.manning[2], g.manning[7], g.manning[17]],
        [0.1, 0.2, 0.03]
    );
}

#[test]
fn boundary_lines_pick_contour_faces() {
    let d = dem();
    let mut m = input(&d, 1.0);
    let line = Geometry::LineString(ring(&[[0.2, 3.0], [0.2, 7.0]]));
    let area = rect(19.0, 0.8, 21.0, 9.2);
    m.boundaries = vec![&line, &area];
    let (g, r) = build(&m).unwrap();
    let west = g.faces.iter().filter(|f| f.boundary == 0);
    assert!(west.clone().all(|f| f.side == Side::West));
    // Longitud de la línea más hasta una celda en cada punta.
    assert!((4..=6).contains(&west.count()));
    let east: Vec<_> = g.faces.iter().filter(|f| f.boundary == 1).collect();
    assert!(east.iter().all(|f| f.side == Side::East));
    assert_eq!(r.faces, vec![r.faces[0], 8, 0]);
}

#[test]
fn rejects_what_cannot_be_meshed() {
    let d = dem();
    assert!(build(&input(&d, 1e-4)).is_err()); // demasiadas celdas
    let mut m = input(&d, 1.0);
    let far = rect(100.0, 100.0, 110.0, 110.0);
    m.domain = Some(&far);
    assert!(build(&m).is_err());
    let mut geographic = dem();
    geographic.crs = Some(Crs::from_epsg(4326).unwrap());
    assert!(build(&input(&geographic, 1.0)).is_err());
}

#[test]
fn finds_the_nearest_free_cell() {
    let mut g = hs_mesh::Grid::rectangular(6, 4, 2.0, 0.03, |_, _| 0.0);
    let p = [5.0, 3.0];
    let c = g.cell_near(p, 0.0).unwrap();
    assert_eq!(g.center(c), p);
    g.active[c] = false;
    assert_eq!(g.cell_near(p, 0.0), None);
    let n = g.cell_near([5.9, 3.0], 1.5).unwrap();
    assert_eq!(g.center(n), [7.0, 3.0]);
    assert_eq!(g.cell_near([500.0, 3.0], 3.0), None);
    assert_eq!(g.cell_near([f64::NAN, 3.0], 3.0), None);
}

#[test]
fn detail_zones_and_network_points_stay_fine() {
    let geo = GeoTransform::north_up(5_000_000.0, 6_000_256.0, 1.0);
    let crs = Some(Crs::from_epsg(5347).unwrap());
    let d = Raster::new(256, 256, geo, crs, vec![10.0; 256 * 256]).unwrap();
    // Más chica que una celda y sin ningún centro adentro.
    let tiny = rect(100.1, 100.1, 100.3, 100.3);
    let mut m = input(&d, 1.0);
    m.coarsen = Some(Coarsen {
        levels: 2,
        relief: 0.0,
        detail: vec![&tiny],
        points: vec![[5_000_150.5, 6_000_150.5]],
    });
    let (g, r) = build(&m).unwrap();
    assert_eq!(r.uniform, 256 * 256);
    assert!(r.active * 2 < r.uniform, "{}", r.active);
    let size = |x: f64, y: f64| {
        let p = [5_000_000.0 + x, 6_000_000.0 + y];
        g.size(g.cell_near(p, 0.0).unwrap())
    };
    assert_eq!((size(100.2, 100.2), size(150.5, 150.5)), (1.0, 1.0));
    assert_eq!(size(200.0, 60.0), 4.0);
    m.coarsen.as_mut().unwrap().levels = 4;
    assert!(build(&m).is_err());
}
