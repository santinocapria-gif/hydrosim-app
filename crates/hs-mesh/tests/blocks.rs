use hs_mesh::{BLOCK, Grid, SIDE, Side};

const NX: usize = 600;

/// Fondo inclinado con un cordón de 0,2 m en la columna 100.
fn ground(x: f64, y: f64) -> f64 {
    let curb = if (100.0..101.0).contains(&x) {
        0.2
    } else {
        0.0
    };
    0.01 * x + 0.02 * y + curb
}

fn fine() -> Grid {
    let mut g = Grid::rectangular(NX, 400, 1.0, 0.03, ground);
    // Un edificio, y lluvia de su techo en una celda vecina.
    for j in 40..45 {
        for i in 30..37 {
            g.active[j * NX + i] = false;
        }
    }
    g.rain_factor[46 * NX + 30] = 8.0;
    g.set_side(Side::West, 0);
    g
}

/// Cada celda fina activa está cubierta por una celda activa, y viceversa.
fn covered(f: &Grid, g: &Grid) {
    let mut area = 0.0;
    for c in (0..g.len()).filter(|c| g.active[*c]) {
        area += g.area(c);
    }
    assert_eq!(area, f.active_cells() as f64);
    for c in 0..f.len() {
        let k = g.cell_at((c % f.nx) as i64, (c / f.nx) as i64);
        assert_eq!(f.active[c], k.is_some_and(|k| g.active[k]), "{c}");
    }
}

#[test]
fn coarsens_only_where_nothing_is_lost() {
    let f = fine();
    let g = f.coarsen(3, 0.05, &vec![false; f.len()]);
    g.validate().unwrap();
    covered(&f, &g);
    assert!(
        g.active_cells() * 2 < f.active_cells(),
        "{}",
        g.active_cells()
    );
    let mut seen = [0; 4];
    for c in (0..g.len()).filter(|c| g.active[*c]) {
        let size = g.size(c);
        seen[size.log2() as usize] += 1;
        let [x, y] = g.center(c);
        // El plano se conserva; el cordón y el contorno son finos.
        if size > 1.0 {
            assert!((g.z[c] - ground(x, y)).abs() < 1e-12);
            assert!((x - 100.5).abs() >= 0.5 + 0.5 * size, "cordón en {x} {y}");
        }
        for side in Side::ALL {
            let near = g.beside(c, side);
            // Una celda grande no toca una pared.
            assert!(size == 1.0 || near[0].is_some());
            for k in near.into_iter().flatten() {
                let ratio = g.size(k) / size;
                assert!((0.5..=2.0).contains(&ratio));
                // Se ven mutuamente.
                assert!(g.beside(k, side.opposite()).contains(&Some(c)));
                assert_eq!(near[1].is_some(), ratio == 0.5);
            }
        }
    }
    assert!(seen.iter().all(|n| *n > 0), "{seen:?}");
}

#[test]
fn rain_and_boundaries_are_kept() {
    let f = fine();
    let g = f.coarsen(2, 0.05, &vec![false; f.len()]);
    let total = |g: &Grid| -> f64 {
        (0..g.len())
            .filter(|c| g.active[*c])
            .map(|c| g.area(c) * g.rain_factor[c])
            .sum()
    };
    assert!((total(&f) - total(&g)).abs() < 1e-9);
    assert_eq!(f.faces.len(), g.faces.len());
    for (a, b) in f.faces.iter().zip(&g.faces) {
        assert_eq!(f.center(a.cell as usize), g.center(b.cell as usize));
        assert_eq!((a.side, a.boundary), (b.side, b.boundary));
    }
}

#[test]
fn detail_stays_fine_and_materials_are_not_mixed() {
    let mut f = Grid::rectangular(512, 512, 2.0, 0.03, |_, _| 0.0);
    for c in 0..f.len() {
        // Un límite de materiales que no cae en el borde de un bloque.
        f.material[c] = u16::from(c % 512 >= 131);
    }
    let mut detail = vec![false; f.len()];
    detail[60 * 512 + 60] = true;
    let g = f.coarsen(3, 0.0, &detail);
    let at = |x, y| g.cell_at(x, y).unwrap();
    assert_eq!(g.size(at(60, 60)), 2.0);
    assert_eq!(g.size(at(131, 128)), 2.0);
    assert_eq!(g.size(at(330, 260)), 16.0);
    for y in 0..512 {
        for x in 0..512 {
            let c = at(x, y);
            assert_eq!(g.material[c], u16::from(x >= 131));
        }
    }
}

#[test]
fn a_raster_position_and_its_cell_agree() {
    let f = fine();
    let g = f.coarsen(3, 0.05, &vec![false; f.len()]);
    let r = g.raster(|c| c as f32);
    assert_eq!(r.len(), NX * 400);
    for (k, v) in r.iter().enumerate() {
        let Some(c) = g.cell_at((k % NX) as i64, (k / NX) as i64) else {
            assert!(v.is_nan() && !f.active[k]);
            continue;
        };
        assert!(if g.active[c] {
            *v == c as f32
        } else {
            v.is_nan()
        });
        let [x, y] = f.center(k);
        if g.active[c] {
            assert_eq!(g.cell_near([x, y], 0.0), Some(c));
        }
    }
}

#[test]
fn empty_blocks_are_not_stored() {
    let mut f = Grid::rectangular(160, 160, 1.0, 0.03, |_, _| 0.0);
    for c in 0..f.len() {
        f.active[c] = c % 160 < 40;
    }
    let g = f.coarsen(0, 0.0, &vec![false; f.len()]);
    assert_eq!(g.len(), (40 / SIDE) * (160 / SIDE) * BLOCK);
    assert_eq!(g.cell_at(100, 100), None);
    covered(&f, &g);
}

#[test]
fn touching_blocks_know_each_other() {
    let f = Grid::rectangular(128, 128, 1.0, 0.03, |_, _| 0.0);
    let g = f.coarsen(2, 0.0, &vec![false; f.len()]);
    let b = g.blocks.as_ref().unwrap();
    let near = b.around();
    for (k, list) in near.iter().enumerate() {
        assert!(!list.contains(&(k as u32)) && list.len() >= 3);
        for o in list {
            assert!(near[*o as usize].contains(&(k as u32)));
            assert!(b.level(k).abs_diff(b.level(*o as usize)) <= 1);
        }
    }
}
