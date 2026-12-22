use hs_gis::{Crs, GeoTransform, Raster};
use hs_mesh::{Coarsen, Crest, MeshInput, Side, build};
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
        crests: vec![],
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

fn flat(nx: usize, ny: usize) -> Raster {
    let geo = GeoTransform::north_up(5_000_000.0, 6_000_000.0 + ny as f64, 1.0);
    let crs = Some(Crs::from_epsg(5347).unwrap());
    Raster::new(nx, ny, geo, crs, vec![1.0; nx * ny]).unwrap()
}

fn line(v: &[[f64; 3]]) -> Geometry {
    Geometry::LineString(
        v.iter()
            .map(|p| [5_000_000.0 + p[0], 6_000_000.0 + p[1], p[2]])
            .collect(),
    )
}

/// Celdas a las que llega el agua desde `from` sin pasar por encima de `top`.
fn reached(g: &hs_mesh::Grid, from: usize, top: f64) -> Vec<bool> {
    let mut seen = vec![false; g.len()];
    let mut todo = vec![from];
    while let Some(c) = todo.pop() {
        if seen[c] || g.z[c] >= top {
            continue;
        }
        seen[c] = true;
        for s in [Side::North, Side::East, Side::South, Side::West] {
            todo.extend(g.beside(c, s).into_iter().flatten());
        }
    }
    seen
}

#[test]
fn a_crest_line_is_a_barrier_without_gaps() {
    let d = flat(40, 30);
    // Quebrada, a cualquier ángulo, con vértices que caen en bordes de celda.
    let wall = line(&[
        [-3.0, 4.3, 2.5],
        [11.0, 13.0, 2.5],
        [11.2, 20.7, 2.5],
        [30.0, 21.0, 2.5],
        [45.0, 2.0, 2.5],
    ]);
    let mut m = input(&d, 1.0);
    m.crests = vec![Crest {
        line: &wall,
        above: None,
    }];
    let (g, r) = build(&m).unwrap();
    let raised: Vec<usize> = (0..g.len()).filter(|c| g.z[*c] > 1.0).collect();
    assert_eq!(raised.len(), r.raised);
    assert!(raised.iter().all(|c| g.z[*c] == 2.5));
    // Una celda de ancho: no más de las que hacen falta.
    assert!((40..=60).contains(&r.raised), "{}", r.raised);
    let seen = reached(&g, g.cell_at(0, 0).unwrap(), 2.0);
    assert!(!seen[g.cell_at(20, 29).unwrap()], "hay un hueco");
    assert!(seen[g.cell_at(20, 0).unwrap()]);
}

#[test]
fn a_crest_can_be_given_by_its_height_and_never_lowers_the_terrain() {
    let d = dem();
    let wall = line(&[[5.0, 5.5, 0.0], [14.9, 5.5, 0.0]]);
    let mut m = input(&d, 1.0);
    m.crests = vec![Crest {
        line: &wall,
        above: Some(0.15),
    }];
    let (plain, _) = build(&input(&d, 1.0)).unwrap();
    let (g, r) = build(&m).unwrap();
    assert_eq!((r.raised, r.buried_crests), (10, 0));
    for c in 0..g.len() {
        let up = g.z[c] - plain.z[c];
        // El coronamiento es el mayor de la celda: el terreno sube 1 por metro.
        assert!(up == 0.0 || (0.15..0.66).contains(&up), "{up}");
    }
    // Con cota 0 en un terreno a 550: no cambia nada, y se avisa.
    m.crests[0].above = None;
    let (g, r) = build(&m).unwrap();
    assert_eq!((r.raised, r.buried_crests), (0, 1));
    assert_eq!(g.z, plain.z);
}

#[test]
fn a_closed_crest_encloses_and_stays_fine_when_cells_grow() {
    let d = flat(256, 256);
    let mut plot = rect(20.3, 20.3, 43.8, 41.2);
    if let Geometry::Polygon { exterior, .. } = &mut plot {
        exterior.iter_mut().for_each(|v| v[2] = 3.0);
    }
    let mut m = input(&d, 1.0);
    m.crests = vec![Crest {
        line: &plot,
        above: None,
    }];
    m.coarsen = Some(Coarsen {
        levels: 2,
        relief: 0.05,
        detail: vec![],
        points: vec![],
    });
    let (g, r) = build(&m).unwrap();
    assert!(r.raised > 0 && r.active * 4 < r.uniform);
    for c in (0..g.len()).filter(|c| g.active[*c] && g.z[*c] > 1.0) {
        assert_eq!((g.z[c], g.size(c)), (3.0, 1.0));
    }
    let at = |x: f64, y: f64| {
        g.cell_near([5_000_000.0 + x, 6_000_000.0 + y], 0.0)
            .unwrap()
    };
    let seen = reached(&g, at(1.0, 1.0), 2.0);
    assert!(!seen[at(32.0, 32.0)] && seen[at(250.0, 250.0)]);
}
