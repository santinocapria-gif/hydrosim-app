//! Algoritmos geométricos planos (XY). Las Z se ignoran salvo donde se indica.

use hs_model::vector::Vertex;

/// Área con signo de un anillo (positiva si es antihoraria). Fórmula del
/// polígono de Gauss; el anillo no repite el primer vértice.
pub fn signed_area(ring: &[Vertex]) -> f64 {
    let n = ring.len();
    if n < 3 {
        return 0.0;
    }
    // Relativo al primer vértice: con coordenadas ~10⁶ no se cancelan dígitos.
    let o = ring[0];
    let mut a = 0.0;
    for w in ring[1..].windows(2) {
        let (p, q) = (w[0], w[1]);
        a += (p[0] - o[0]) * (q[1] - o[1]) - (q[0] - o[0]) * (p[1] - o[1]);
    }
    0.5 * a
}

/// Área de un polígono descontando los huecos.
pub fn polygon_area(exterior: &[Vertex], holes: &[Vec<Vertex>]) -> f64 {
    signed_area(exterior).abs() - holes.iter().map(|h| signed_area(h).abs()).sum::<f64>()
}

/// Longitud plana de una polilínea (abierta).
pub fn length(line: &[Vertex]) -> f64 {
    line.windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

/// Punto más cercano a `p` sobre el segmento `a`–`b`, con parámetro `t∈[0,1]`.
pub fn closest_on_segment(p: [f64; 2], a: Vertex, b: Vertex) -> ([f64; 2], f64) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
    };
    ([a[0] + t * dx, a[1] + t * dy], t)
}

pub fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Punto dentro de polígono (regla par-impar).
pub fn point_in_ring(p: [f64; 2], ring: &[Vertex]) -> bool {
    let n = ring.len();
    let mut inside = false;
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Orientación del triplete (signo del producto vectorial).
fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// ¿Se cortan los segmentos `p1p2` y `q1q2`? (incluye contacto y solape).
pub fn segments_intersect(p1: [f64; 2], p2: [f64; 2], q1: [f64; 2], q2: [f64; 2]) -> bool {
    let d1 = orient(q1, q2, p1);
    let d2 = orient(q1, q2, p2);
    let d3 = orient(p1, p2, q1);
    let d4 = orient(p1, p2, q2);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return true;
    }
    let on = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        c[0] >= a[0].min(b[0])
            && c[0] <= a[0].max(b[0])
            && c[1] >= a[1].min(b[1])
            && c[1] <= a[1].max(b[1])
    };
    (d1 == 0.0 && on(q1, q2, p1))
        || (d2 == 0.0 && on(q1, q2, p2))
        || (d3 == 0.0 && on(p1, p2, q1))
        || (d4 == 0.0 && on(p1, p2, q2))
}

/// Un par de aristas no adyacentes que se cortan en un anillo cerrado, o
/// `None` si el anillo es simple. Recorre las aristas de izquierda a derecha y
/// compara sólo las que se superponen en X.
pub fn ring_self_intersection(ring: &[Vertex]) -> Option<(usize, usize)> {
    let n = ring.len();
    if n < 4 {
        return None;
    }
    let p = |i: usize| [ring[i % n][0], ring[i % n][1]];
    let span = |i: usize| {
        let (a, b) = (p(i)[0], p(i + 1)[0]);
        (a.min(b), a.max(b))
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|a, b| span(*a).0.total_cmp(&span(*b).0));
    for (k, &i) in order.iter().enumerate() {
        let right = span(i).1;
        for &j in order[k + 1..].iter().take_while(|j| span(**j).0 <= right) {
            let (i, j) = (i.min(j), i.max(j));
            let adjacent = j == i + 1 || (i == 0 && j == n - 1);
            if !adjacent && segments_intersect(p(i), p(i + 1), p(j), p(j + 1)) {
                return Some((i, j));
            }
        }
    }
    None
}

/// Discretiza un arco de centro `c`, radio `r`, de `a0` a `a1` (radianes,
/// sentido antihorario si `a1 > a0`). La flecha (distancia cuerda-arco) no
/// supera `tol`, y el paso angular no supera 10°. Incluye ambos extremos.
pub fn arc_points(c: [f64; 2], r: f64, a0: f64, a1: f64, tol: f64) -> Vec<[f64; 2]> {
    let sweep = a1 - a0;
    let max_step = if r > tol {
        2.0 * (1.0 - tol / r).acos()
    } else {
        std::f64::consts::FRAC_PI_2
    };
    let max_step = max_step.min(10f64.to_radians()).max(1e-3);
    let n = ((sweep.abs() / max_step).ceil() as usize).max(1);
    (0..=n)
        .map(|i| {
            let a = a0 + sweep * i as f64 / n as f64;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect()
}

/// Puntos intermedios (sin extremos) de un segmento con *bulge* de CAD
/// (`bulge = tan(θ/4)`, positivo = antihorario).
pub fn bulge_points(p0: [f64; 2], p1: [f64; 2], bulge: f64, tol: f64) -> Vec<[f64; 2]> {
    if bulge.abs() < 1e-12 {
        return Vec::new();
    }
    let chord = dist(p0, p1);
    if chord == 0.0 {
        return Vec::new();
    }
    let theta = 4.0 * bulge.atan(); // ángulo incluido con signo
    let r = chord / (2.0 * (theta / 2.0).sin().abs());
    // Centro: punto medio desplazado sobre la normal a la cuerda.
    let m = [(p0[0] + p1[0]) / 2.0, (p0[1] + p1[1]) / 2.0];
    let d = r * (theta / 2.0).cos().abs();
    let (ux, uy) = ((p1[0] - p0[0]) / chord, (p1[1] - p0[1]) / chord);
    // Normal izquierda; el centro queda a la izquierda si el arco es
    // antihorario y menor a 180°.
    let side = if (bulge > 0.0) == (bulge.abs() < 1.0) {
        1.0
    } else {
        -1.0
    };
    let c = [m[0] - uy * d * side, m[1] + ux * d * side];
    let a0 = (p0[1] - c[1]).atan2(p0[0] - c[0]);
    let pts = arc_points(c, r, a0, a0 + theta, tol);
    pts[1..pts.len() - 1].to_vec()
}

/// Triangulación por recorte de orejas de un anillo simple (sin huecos).
/// Devuelve índices de triángulos. O(n²); pensado para visualización.
/// Si el anillo no es simple puede devolver una cobertura parcial.
pub fn triangulate_ring(ring: &[Vertex]) -> Vec<[usize; 3]> {
    let n = ring.len();
    if n < 3 {
        return Vec::new();
    }
    let ccw = signed_area(ring) > 0.0;
    let mut idx: Vec<usize> = if ccw {
        (0..n).collect()
    } else {
        (0..n).rev().collect()
    };
    let p = |i: usize| [ring[i][0], ring[i][1]];
    let mut tris = Vec::with_capacity(n - 2);
    let mut guard = 0;
    while idx.len() > 3 && guard < 2 * n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            let (ia, ib, ic) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            let (a, b, c) = (p(ia), p(ib), p(ic));
            if orient(a, b, c) <= 0.0 {
                continue; // vértice reflejo
            }
            let contains = idx.iter().any(|&j| {
                if j == ia || j == ib || j == ic {
                    return false;
                }
                let q = p(j);
                // Un vértice repetido (unión con un hueco) no tapa la oreja.
                q != a
                    && q != b
                    && q != c
                    && orient(a, b, q) >= 0.0
                    && orient(b, c, q) >= 0.0
                    && orient(c, a, q) >= 0.0
            });
            if !contains {
                tris.push([ia, ib, ic]);
                idx.remove(k);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break; // anillo no simple o degenerado
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0], idx[1], idx[2]]);
    }
    tris
}

/// Une los huecos al anillo exterior con cortes de ida y vuelta.
fn join_holes(exterior: &[Vertex], holes: &[Vec<Vertex>]) -> Vec<Vertex> {
    let oriented = |r: &[Vertex], ccw: bool| {
        let mut r = r.to_vec();
        if (signed_area(&r) > 0.0) != ccw {
            r.reverse();
        }
        r
    };
    let p = |v: &Vertex| [v[0], v[1]];
    let mut ring = oriented(exterior, true);
    let mut left: Vec<Vec<Vertex>> = holes
        .iter()
        .filter(|h| h.len() >= 3)
        .map(|h| oriented(h, false))
        .collect();
    while !left.is_empty() {
        // El corte más corto que no cruza ningún borde.
        let mut cuts: Vec<(f64, usize, usize, usize)> = Vec::new();
        for (h, hole) in left.iter().enumerate() {
            for (j, q) in hole.iter().enumerate() {
                for (i, r) in ring.iter().enumerate() {
                    cuts.push((dist(p(q), p(r)), h, j, i));
                }
            }
        }
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let clear = |h: usize, j: usize, i: usize| {
            let (a, b) = (p(&left[h][j]), p(&ring[i]));
            std::iter::once(&ring).chain(&left).all(|r| {
                (0..r.len()).all(|k| {
                    let (c, d) = (p(&r[k]), p(&r[(k + 1) % r.len()]));
                    c == a || c == b || d == a || d == b || !segments_intersect(a, b, c, d)
                })
            })
        };
        let Some(&(_, h, j, i)) = cuts.iter().find(|c| clear(c.1, c.2, c.3)) else {
            break; // hueco fuera del anillo o cruzado con él
        };
        let mut hole = left.swap_remove(h);
        hole.rotate_left(j);
        let back = [hole[0], ring[i]];
        ring.splice(i + 1..i + 1, hole.into_iter().chain(back));
    }
    ring
}

/// Triángulos de un polígono con huecos. Para visualización.
pub fn triangulate(exterior: &[Vertex], holes: &[Vec<Vertex>]) -> Vec<[Vertex; 3]> {
    let ring = join_holes(exterior, holes);
    triangulate_ring(&ring)
        .into_iter()
        .map(|t| t.map(|k| ring[k]))
        .collect()
}

/// Prisma recto: techo y paredes, sin piso. Triángulos con la normal de cada
/// vértice, hacia afuera. Para visualización.
pub fn prism(
    exterior: &[Vertex],
    holes: &[Vec<Vertex>],
    base: f64,
    top: f64,
) -> Vec<(Vertex, [f32; 3])> {
    let mut out = Vec::new();
    for t in triangulate(exterior, holes) {
        out.extend(t.map(|v| ([v[0], v[1], top], [0.0, 0.0, 1.0])));
    }
    for (r, outer) in std::iter::once((exterior, true)).chain(holes.iter().map(|h| (&h[..], false)))
    {
        let s = if (signed_area(r) > 0.0) == outer {
            1.0
        } else {
            -1.0
        };
        for k in 0..r.len() {
            let (a, b) = (r[k], r[(k + 1) % r.len()]);
            let l = dist([a[0], a[1]], [b[0], b[1]]);
            if l == 0.0 {
                continue;
            }
            let n = [
                (s * (b[1] - a[1]) / l) as f32,
                (s * (a[0] - b[0]) / l) as f32,
                0.0,
            ];
            let v = |q: Vertex, z: f64| ([q[0], q[1], z], n);
            out.extend([
                v(a, base),
                v(b, base),
                v(b, top),
                v(a, base),
                v(b, top),
                v(a, top),
            ]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_and_orientation() {
        let sq = [
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 3.0, 0.0],
            [0.0, 3.0, 0.0],
        ];
        assert_eq!(signed_area(&sq), 6.0);
        let mut cw = sq;
        cw.reverse();
        assert_eq!(signed_area(&cw), -6.0);
    }

    /// Coordenadas POSGAR (~6·10⁶): sin trasladar se pierden milésimas de m².
    #[test]
    fn area_is_exact_with_large_coordinates() {
        let (x, y) = (5_512_345.123, 6_170_987.377);
        let r = [
            [x, y, 0.0],
            [x + 0.1, y, 0.0],
            [x + 0.1, y + 0.1, 0.0],
            [x, y + 0.1, 0.0],
        ];
        assert!((signed_area(&r) - 0.01).abs() < 1e-7, "{}", signed_area(&r));
    }

    #[test]
    fn polygon_area_subtracts_holes() {
        let sq = |a: f64, b: f64| vec![[a, a, 0.0], [b, a, 0.0], [b, b, 0.0], [a, b, 0.0]];
        assert_eq!(polygon_area(&sq(0.0, 10.0), &[sq(1.0, 3.0)]), 96.0);
        let mut cw = sq(0.0, 10.0);
        cw.reverse();
        assert_eq!(polygon_area(&cw, &[sq(1.0, 3.0), sq(4.0, 5.0)]), 95.0);
    }

    #[test]
    fn ear_clipping_covers_concave_polygon() {
        // "L" de área 3, horaria para probar la reorientación.
        let mut l = vec![
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ];
        l.reverse();
        let t = triangulate_ring(&l);
        assert_eq!(t.len(), 4);
        let sum: f64 = t
            .iter()
            .map(|t| signed_area(&[l[t[0]], l[t[1]], l[t[2]]]).abs())
            .sum();
        assert!((sum - 3.0).abs() < 1e-12);
    }

    #[test]
    fn bowtie_is_self_intersecting() {
        let bow = [
            [0.0, 0.0, 0.0],
            [2.0, 2.0, 0.0],
            [2.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
        ];
        assert!(ring_self_intersection(&bow).is_some());
        let sq = [
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ];
        assert!(ring_self_intersection(&sq).is_none());
        // Un anillo largo y simple, y el mismo con un vértice cruzado.
        let mut ring: Vec<Vertex> = (0..400)
            .map(|k| {
                let a = k as f64 * std::f64::consts::TAU / 400.0;
                let r = 10.0 + (k % 2) as f64;
                [r * a.cos(), r * a.sin(), 0.0]
            })
            .collect();
        assert!(ring_self_intersection(&ring).is_none());
        ring[100] = [0.0, -20.0, 0.0];
        assert!(ring_self_intersection(&ring).is_some());
    }

    #[test]
    fn half_circle_bulge() {
        // bulge 1 = semicírculo antihorario de (0,0) a (2,0): pasa por (1,-1).
        let pts = bulge_points([0.0, 0.0], [2.0, 0.0], 1.0, 0.001);
        assert!(!pts.is_empty());
        for p in &pts {
            assert!((dist(*p, [1.0, 0.0]) - 1.0).abs() < 1e-9);
            assert!(p[1] < 1e-9, "antihorario de izq. a der. va por abajo");
        }
        // bulge −1: por arriba.
        let up = bulge_points([0.0, 0.0], [2.0, 0.0], -1.0, 0.001);
        assert!(up.iter().all(|p| p[1] > -1e-9));
    }

    #[test]
    fn quarter_bulge_radius() {
        // 90°: bulge = tan(22.5°). Cuerda √2 → radio 1.
        let b = 22.5f64.to_radians().tan();
        let pts = bulge_points([1.0, 0.0], [0.0, 1.0], b, 1e-4);
        for p in &pts {
            assert!((dist(*p, [0.0, 0.0]) - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn arc_sagitta_within_tolerance() {
        let tol = 0.01;
        let pts = arc_points([0.0, 0.0], 50.0, 0.0, std::f64::consts::TAU, tol);
        for w in pts.windows(2) {
            let m = [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0];
            assert!(50.0 - dist(m, [0.0, 0.0]) <= tol + 1e-12);
        }
    }

    #[test]
    fn prism_with_courtyards_has_the_exact_roof_and_outward_walls() {
        let sq = |x: f64, y: f64, l: f64| {
            vec![
                [x, y, 0.0],
                [x + l, y, 0.0],
                [x + l, y + l, 0.0],
                [x, y + l, 0.0],
            ]
        };
        let (x, y) = (5_512_345.0, 6_170_987.0);
        let ext = sq(x, y, 10.0);
        let mut holes = vec![sq(x + 1.0, y + 1.0, 3.0), sq(x + 5.0, y + 5.0, 2.0)];
        holes[1].reverse();
        let v = prism(&ext, &holes, 1.0, 4.0);
        let inside =
            |p: [f64; 2]| point_in_ring(p, &ext) && !holes.iter().any(|h| point_in_ring(p, h));
        let mut roof = 0.0;
        for t in v.chunks(3) {
            let (p, n) = (t[0].0, t[0].1);
            let mid = [0, 1, 2].map(|k| (t[0].0[k] + t[1].0[k] + t[2].0[k]) / 3.0);
            if n[2] > 0.0 {
                assert_eq!(p[2], 4.0);
                roof += signed_area(&[t[0].0, t[1].0, t[2].0]).abs();
                assert!(inside([mid[0], mid[1]]));
            } else {
                let at = |s: f64| [mid[0] + s * n[0] as f64, mid[1] + s * n[1] as f64];
                assert!(!inside(at(0.1)) && inside(at(-0.1)), "{mid:?} {n:?}");
            }
        }
        assert!((roof - (100.0 - 9.0 - 4.0)).abs() < 1e-9, "{roof}");
        assert_eq!(v.iter().filter(|q| q.1[2] == 0.0).count(), 12 * 6);
    }
}
