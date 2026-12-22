use hs_gis::{Crs, GeoTransform, Raster};
use hs_terrain::hydro::{Basin, Basins, NONE, analyze, basin_polygons, outline};

fn raster(w: usize, h: usize, cell: f64, f: impl Fn(usize, usize) -> f32) -> Raster {
    let data = (0..w * h).map(|c| f(c % w, c / w)).collect();
    Raster::new(
        w,
        h,
        GeoTransform::north_up(5_500_000.0, 6_170_000.0, cell),
        Some(Crs::from_epsg(5347).unwrap()),
        data,
    )
    .unwrap()
}

/// Ruido reproducible, con muchas depresiones y un hueco de NoData.
fn rough() -> Raster {
    raster(80, 60, 2.0, |x, y| {
        if (30..35).contains(&x) && (20..24).contains(&y) {
            return f32::NAN;
        }
        let k = (x * 73_856_093) ^ (y * 19_349_663);
        10.0 - 0.05 * x as f32 + ((k % 1000) as f32) / 500.0
    })
}

fn area(ring: &[[f64; 2]]) -> f64 {
    let n = ring.len();
    let o = ring[0];
    (0..n)
        .map(|i| {
            let (p, q) = (ring[i], ring[(i + 1) % n]);
            (p[0] - o[0]) * (q[1] - o[1]) - (q[0] - o[0]) * (p[1] - o[1])
        })
        .sum::<f64>()
        .abs()
        / 2.0
}

/// A mano: pozo de 3×3 celdas de 2 m y 1,5 m de hondo → 36 m², 54 m³.
#[test]
fn depression_volume_by_hand() {
    let r = raster(7, 7, 2.0, |x, y| {
        if (2..5).contains(&x) && (2..5).contains(&y) {
            8.5
        } else {
            10.0
        }
    });
    let a = analyze(&r).unwrap();
    assert_eq!(a.depressions.len(), 1);
    let d = a.depressions[0];
    assert_eq!((d.area_m2, d.volume_m3), (36.0, 54.0));
    assert_eq!((d.max_depth_m, d.spill_m), (1.5, 10.0));
}

#[test]
fn plane_drains_straight_down() {
    let r = raster(6, 9, 1.0, |_, y| 10.0 - y as f32);
    let a = analyze(&r).unwrap();
    assert!(a.depressions.is_empty());
    for x in 0..6 {
        assert_eq!(a.accumulation[8 * 6 + x], 9);
        assert_eq!(a.receiver[8 * 6 + x], NONE);
    }
}

#[test]
fn every_cell_drains_out_exactly_once() {
    let r = rough();
    let a = analyze(&r).unwrap();
    let valid = r.data.iter().filter(|z| !z.is_nan()).count();
    let out: u64 = (0..r.data.len())
        .filter(|c| a.receiver[*c] == NONE)
        .map(|c| a.accumulation[c] as u64)
        .sum();
    assert_eq!(out, valid as u64);
    for (c, z) in r.data.iter().enumerate() {
        if z.is_nan() {
            continue;
        }
        assert!(a.filled[c] >= *z);
        let (mut k, mut steps) = (c as u32, 0);
        while k != NONE {
            let to = a.receiver[k as usize];
            if to != NONE {
                assert!(a.filled[to as usize] <= a.filled[k as usize]);
            }
            k = to;
            steps += 1;
            assert!(steps <= valid, "ciclo desde {c}");
        }
    }
    // El volumen de las depresiones es el del relleno.
    let fill: f64 = r
        .data
        .iter()
        .zip(&a.filled)
        .filter(|(z, _)| !z.is_nan())
        .map(|(z, f)| (*f as f64 - *z as f64) * 4.0)
        .sum();
    let dep: f64 = a.depressions.iter().map(|d| d.volume_m3).sum();
    assert!((fill - dep).abs() < 1e-9 * fill);
}

#[test]
fn basins_partition_the_terrain() {
    let r = rough();
    let a = analyze(&r).unwrap();
    let b = a.delineate(&r, 400.0).unwrap();
    assert!(b.basins.len() > 2, "{}", b.basins.len());
    let valid = r.data.iter().filter(|z| !z.is_nan()).count() as f64 * 4.0;
    let sum: f64 = b.basins.iter().map(|b| b.area_m2).sum();
    assert_eq!(sum + b.unassigned_m2, valid);
    for (i, basin) in b.basins.iter().enumerate() {
        let c = basin.outlet_cell;
        assert_eq!(b.label[c as usize], i as u32);
        // Aguas arriba de la salida = acumulación, por dos caminos.
        let up = a.upstream(c).iter().filter(|x| **x).count();
        assert_eq!(up, a.accumulation[c as usize] as usize);
        // El contorno encierra el área de la cuenca.
        let rings = outline(&r, |k| b.label[k] == i as u32);
        let outer = area(&rings[0]);
        let rest: f64 = rings[1..].iter().map(|x| area(x)).sum();
        assert!(outer + rest + 1e-6 >= basin.area_m2 && outer - rest <= basin.area_m2 + 1e-6);
    }
}

#[test]
fn outline_of_a_block_with_hole() {
    let r = raster(6, 6, 1.0, |_, _| 1.0);
    let rings = outline(&r, |c| {
        let (x, y) = (c % 6, c / 6);
        (1..5).contains(&x) && (1..5).contains(&y) && !(x == 2 && y == 2)
    });
    assert_eq!(rings.len(), 2);
    assert_eq!(rings[0].len(), 4);
    assert_eq!((area(&rings[0]), area(&rings[1])), (16.0, 1.0));
}

#[test]
fn needs_metric_crs() {
    let mut r = raster(5, 5, 1.0, |_, _| 1.0);
    r.crs = Some(Crs::from_epsg(4326).unwrap());
    assert!(analyze(&r).is_err());
    r.crs = None;
    assert!(analyze(&r).is_err());
}

/// Las cuencas pasadas a polígonos (con huecos) conservan el área de celdas.
#[test]
fn basin_polygons_keep_cell_area() {
    let r = rough();
    let a = analyze(&r).unwrap();
    let b = a.delineate(&r, 400.0).unwrap();
    let polys = basin_polygons(&r, &b);
    assert_eq!(polys.len(), b.basins.len());
    for (b, parts) in b.basins.iter().zip(&polys) {
        assert!(!parts.is_empty());
        let s: f64 = parts
            .iter()
            .map(|p| area(&p.exterior) - p.holes.iter().map(|h| area(h)).sum::<f64>())
            .sum();
        assert!((s - b.area_m2).abs() < 1e-6, "{s} ≠ {}", b.area_m2);
    }
}

/// Anillo de 5×5 con hueco de 3×3: un polígono y un hueco.
#[test]
fn hole_is_assigned_to_its_polygon() {
    let r = raster(9, 7, 1.0, |_, _| 0.0);
    let inside = |x: usize, y: usize| {
        (1..6).contains(&x) && (1..6).contains(&y) && !((2..5).contains(&x) && (2..5).contains(&y))
    };
    let label = (0..63)
        .map(|c| if inside(c % 9, c / 9) { 0 } else { NONE })
        .collect();
    let b = Basins {
        label,
        basins: vec![Basin {
            outlet_cell: 10,
            outlet: [0.0, 0.0],
            area_m2: 16.0,
        }],
        unassigned_m2: 0.0,
    };
    let p = &basin_polygons(&r, &b)[0];
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].holes.len(), 1);
    assert_eq!((area(&p[0].exterior), area(&p[0].holes[0])), (25.0, 9.0));
}

/// Ladera hacia el este con leve caída al sur: el agua sale por el borde
/// este; no se junta en un falso colector a lo largo del borde del DEM.
#[test]
fn slope_leaves_through_the_edge() {
    let r = raster(8, 6, 1.0, |x, y| 20.0 - x as f32 - 0.25 * y as f32);
    let a = analyze(&r).unwrap();
    for y in 0..6 {
        let c = y * 8 + 7;
        assert_eq!((a.receiver[c], a.accumulation[c]), (NONE, 8), "fila {y}");
    }
}

/// En un cono el aporte por celda a una distancia dada es igual en todas las
/// direcciones. D8 lo junta en ocho rayos; D∞, no.
#[test]
fn dinf_spreads_evenly_on_a_cone() {
    const N: usize = 121;
    let r = raster(N, N, 1.0, |x, y| {
        200.0 - (x as f32 - 60.0).hypot(y as f32 - 60.0)
    });
    let f = analyze(&r).unwrap();
    let mut error = [0.0f64; 2];
    let mut n = 0.0;
    for c in 0..N * N {
        let d = (c % N) as f64 - 60.0;
        let d = d.hypot((c / N) as f64 - 60.0);
        if (39.5..40.5).contains(&d) {
            // π d² / 2 π d
            let exact = d / 2.0;
            let far = |a: f64| (a / exact - 1.0).powi(2);
            error[0] += far(f.accumulation[c] as f64);
            error[1] += far(f.spread[c] as f64);
            n += 1.0;
        }
    }
    let [d8, dinf] = error.map(|e| (e / n).sqrt());
    assert!(dinf < 0.35 && dinf < 0.4 * d8, "{d8} {dinf}");
}

/// Con depresiones, llanos y huecos sin dato, todo sale una sola vez.
#[test]
fn dinf_loses_nothing() {
    let mut r = rough();
    r.data[15 * r.width + 12] = f32::NAN;
    let f = analyze(&r).unwrap();
    let valid = r.data.iter().filter(|z| !z.is_nan()).count();
    let out: f64 = (0..r.data.len())
        .filter(|c| !r.data[*c].is_nan() && f.receiver[*c] == NONE)
        .map(|c| f.spread[c] as f64)
        .sum();
    assert!((out / valid as f64 - 1.0).abs() < 1e-5, "{out} {valid}");
}
