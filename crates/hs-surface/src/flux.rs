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

/// Cara interior, con reconstrucción hidrostática de Chen y Noelle.
pub(crate) fn interior(l: State, r: State) -> Flux {
    let (wl, wr) = (l.z + l.h, r.z + r.h);
    let zs = l.z.max(r.z).min(wl.min(wr));
    let hl = (wl - zs).min(l.h).max(0.0);
    let hr = (wr - zs).min(r.h).max(0.0);
    let (mass, p, tangential) = hllc(hl, l.u, l.v, hr, r.u, r.v);
    Flux {
        mass,
        normal_left: p + 0.5 * G * (l.h + hl) * (zs - l.z),
        normal_right: p + 0.5 * G * (r.h + hr) * (zs - r.z),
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
