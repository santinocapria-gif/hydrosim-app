//! Flujo numérico entre dos estados.

use crate::solver::G;

/// Valores de una celda en una de sus caras.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct State {
    pub h: f64,
    pub z: f64,
    /// Velocidad normal a la cara, positiva de izquierda a derecha.
    pub u: f64,
    /// Velocidad tangencial.
    pub v: f64,
}

/// Flujo por unidad de ancho a través de una cara. El de cantidad de
/// movimiento normal difiere a cada lado por el término de fondo.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Flux {
    pub mass: f64,
    pub normal_left: f64,
    pub normal_right: f64,
    pub tangential: f64,
}

/// HLLC para aguas someras: `(masa, cantidad de movimiento normal, tangencial)`.
fn hllc(hl: f64, ul: f64, vl: f64, hr: f64, ur: f64, vr: f64) -> (f64, f64, f64) {
    if hl <= 0.0 && hr <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let (cl, cr) = ((G * hl).sqrt(), (G * hr).sqrt());
    let (sl, sr) = if hl <= 0.0 {
        (ur - 2.0 * cr, ur + cr)
    } else if hr <= 0.0 {
        (ul - cl, ul + 2.0 * cl)
    } else {
        let cs = (0.5 * (cl + cr) + 0.25 * (ul - ur)).max(0.0);
        let us = 0.5 * (ul + ur) + cl - cr;
        ((ul - cl).min(us - cs), (ur + cr).max(us + cs))
    };
    let (ml, mr) = (hl * ul, hr * ur);
    let (pl, pr) = (ml * ul + 0.5 * G * hl * hl, mr * ur + 0.5 * G * hr * hr);
    let (m, p) = if sl >= 0.0 {
        (ml, pl)
    } else if sr <= 0.0 {
        (mr, pr)
    } else {
        let d = 1.0 / (sr - sl);
        (
            (sr * ml - sl * mr + sl * sr * (hr - hl)) * d,
            (sr * pl - sl * pr + sl * sr * (mr - ml)) * d,
        )
    };
    (m, p, if m > 0.0 { m * vl } else { m * vr })
}

/// Tirante y velocidad sobre un escalón que sube `rise`, para agua que va hacia
/// él con tirante `h` y velocidad `u`: conserva el caudal y la energía. Si la
/// energía no alcanza pasa lo que da en régimen crítico, como en un vertedero.
fn climb(h: f64, u: f64, rise: f64) -> (f64, f64) {
    let e = h + u * u / (2.0 * G) - rise;
    if e <= 0.0 {
        return (0.0, 0.0);
    }
    let q = h * u;
    // Cuánto del caudal crítico para esa energía, al cuadrado.
    let m = 27.0 * q * q / (8.0 * G * e * e * e);
    if m >= 1.0 {
        let d = 2.0 / 3.0 * e;
        return (d, (G * d).sqrt());
    }
    // `d³ − e d² + q²/2g = 0` con `d = e (1 − 2y/3)` es `y (3 − 2y)² = 2m`; en
    // `y0` el error es de menos de 15 % y tres pasos de Newton lo llevan a nada.
    let mut y = 0.5 * m / (1.0 + (1.0 - m).sqrt());
    for _ in 0..3 {
        let a = 3.0 - 2.0 * y;
        y = (y - (y * a * a - 2.0 * m) / (a * (3.0 - 6.0 * y).max(1e-3))).min(0.5);
    }
    let d = if u * u <= G * h {
        e * (1.0 - 2.0 / 3.0 * y)
    } else {
        // La otra raíz positiva: el régimen supercrítico sigue siéndolo.
        e / 3.0 * (y + (3.0 * y * (2.0 - y)).sqrt())
    };
    if d > 0.0 { (d, q / d) } else { (0.0, 0.0) }
}

/// Desnivel, relativo al tirante, desde el que cuenta la energía.
const STEP: f64 = 1e-6;

/// Valores de `s` sobre el fondo común de la cara, `zs`, y el empuje que el
/// escalón le hace. `up` es cuánto sube el escalón y `u` la velocidad hacia él.
///
/// El agua que baja o está quieta usa la reconstrucción hidrostática de Chen y
/// Noelle; con ella sola, la que sube pierde la energía de velocidad que gana
/// al acercarse y un cordón deja pasar un tercio menos de lo que debe.
fn onto(s: &State, zs: f64, up: f64, u: f64) -> (f64, f64, f64) {
    if u > 0.0 && up > STEP * s.h {
        let (h, v) = climb(s.h, u, up);
        let q = h * v;
        let push = q * q / s.h - q * v + 0.5 * G * (s.h - h) * (s.h + h);
        return (h, v, push);
    }
    let h = (s.z + s.h - zs).min(s.h).max(0.0);
    (h, u, 0.5 * G * (s.h + h) * (zs - s.z))
}

/// Cara interior.
pub(crate) fn interior(l: State, r: State) -> Flux {
    let (wl, wr) = (l.z + l.h, r.z + r.h);
    let zs = l.z.max(r.z).min(wl.min(wr));
    let (hl, ul, push_l) = onto(&l, zs, r.z - l.z, l.u);
    let (hr, ur, push_r) = onto(&r, zs, l.z - r.z, -r.u);
    let (mass, p, tangential) = hllc(hl, ul, l.v, hr, -ur, r.v);
    Flux {
        mass,
        normal_left: p + push_l,
        normal_right: p + push_r,
        tangential,
    }
}

/// Las funciones de borde reciben el estado interior con `u` positiva hacia
/// afuera y devuelven `(masa saliente, empuje normal saliente, tangencial)`.
pub(crate) type EdgeFlux = (f64, f64, f64);

pub(crate) fn wall(s: State) -> EdgeFlux {
    let (_, p, _) = hllc(s.h, s.u, s.v, s.h, -s.u, s.v);
    (0.0, p, 0.0)
}

/// Pared a la derecha del estado.
pub(crate) fn wall_after(s: State) -> Flux {
    Flux {
        normal_left: wall(s).1,
        ..Default::default()
    }
}

/// Pared a la izquierda del estado.
pub(crate) fn wall_before(s: State) -> Flux {
    Flux {
        normal_right: wall(State { u: -s.u, ..s }).1,
        ..Default::default()
    }
}

/// Caída libre: aguas abajo seco, o sea régimen crítico en el borde.
pub(crate) fn free_fall(s: State) -> EdgeFlux {
    let (m, p, t) = hllc(s.h, s.u, s.v, 0.0, s.u, s.v);
    if m > 0.0 { (m, p, t) } else { wall(s) }
}

/// Tirante normal de Manning con la pendiente indicada.
pub(crate) fn normal_depth(s: State, slope: f64, manning: f64) -> EdgeFlux {
    if s.h <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let u = s.h.powf(2.0 / 3.0) * slope.sqrt() / manning;
    let m = s.h * u;
    (m, m * u + 0.5 * G * s.h * s.h, m * s.v)
}

/// Nivel impuesto; la velocidad exterior conserva el invariante de Riemann que
/// sale del dominio. El agua que entra lo hace:
/// - a lo sumo en régimen crítico: con sólo el nivel no se puede definir una
///   entrada supercrítica, y sin ese tope se realimenta con la del interior;
/// - perpendicular al borde: copiarle la velocidad tangencial interior crea
///   cantidad de movimiento.
pub(crate) fn stage(s: State, level: f64) -> EdgeFlux {
    let h = (level - s.z).max(0.0);
    let c = (G * h).sqrt();
    let u = (s.u + 2.0 * ((G * s.h).sqrt() - c)).max(-c);
    hllc(s.h, s.u, s.v, h, u, 0.0)
}

/// Caudal específico entrante `q` (m²/s).
pub(crate) fn inflow(s: State, q: f64) -> EdgeFlux {
    if q <= 0.0 {
        return wall(s);
    }
    let h = s.h.max((q * q / G).cbrt());
    (-q, q * q / h + 0.5 * G * s.h * s.h, 0.0)
}

/// Caudal específico saliente `q` (m²/s), con la velocidad tangencial del agua
/// que sale.
pub(crate) fn outflow(s: State, q: f64) -> EdgeFlux {
    if q <= 0.0 || s.h <= 0.0 {
        return wall(s);
    }
    (q, q * q / s.h + 0.5 * G * s.h * s.h, q * s.v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn climbing_a_step_keeps_flow_and_energy() {
        let energy = |h: f64, u: f64| h + u * u / (2.0 * G);
        let mut choked = 0;
        for h in [1e-4, 0.02, 0.3, 4.0f64] {
            for froude in [1e-3, 0.1, 0.5, 0.9, 0.99, 1.01, 1.5, 4.0] {
                let u = froude * (G * h).sqrt();
                for part in [1e-5, 0.01, 0.2, 0.6, 0.99] {
                    let rise = part * energy(h, u);
                    let (d, v) = climb(h, u, rise);
                    let left = energy(h, u) - rise;
                    assert!(
                        (energy(d, v) / left - 1.0).abs() < 1e-6,
                        "{h} {froude} {part}"
                    );
                    if (d * v / (h * u) - 1.0).abs() < 1e-12 {
                        // Sigue del mismo lado del régimen crítico.
                        assert_eq!(v * v <= G * d, froude < 1.0, "{h} {froude} {part}");
                    } else {
                        choked += 1;
                        assert!(d * v < h * u);
                        assert!((v * v / (G * d) - 1.0).abs() < 1e-12);
                    }
                }
                assert_eq!(climb(h, u, 1.001 * energy(h, u)), (0.0, 0.0));
            }
        }
        assert!(choked > 10, "{choked}");
    }

    /// Sin saltos al cambiar de rama: el flujo tiene que ser continuo.
    #[test]
    fn climbing_a_step_is_continuous() {
        let (h, n) = (0.3f64, 20_000);
        for rise in [0.01, 0.1, 0.35] {
            let at = |k: usize| climb(h, 4.0 * k as f64 / n as f64, rise);
            for k in 1..n {
                let (a, b) = (at(k), at(k + 1));
                let jump = (a.0 * a.1 - b.0 * b.1).abs();
                assert!(jump < 2e-3 * h, "{rise} {k}: {a:?} {b:?}");
            }
        }
    }
}
