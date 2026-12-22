//! Infiltración puntual, aplicable por celda o por subcuenca.
//!
//! Horton, Green-Ampt y Número de Curva siguen los algoritmos de EPA SWMM
//! 5.2.4 (`infil.c`, dominio público; Rossman y Huber, 2016, *SWMM Reference
//! Manual Vol. I*), reescritos en SI. `tests/swmm_oracle.rs` los compara con
//! el motor original.

use hs_model::hydrology::InfiltrationModel;

const FT: f64 = 0.3048;
/// Tasa considerada nula (1e-10 ft/s en SWMM).
const ZERO_RATE: f64 = 1e-10 * FT;
/// Lámina mínima para que CN siga infiltrando sin lluvia (0,05 in).
const MIN_DEPTH: f64 = 0.004167 * FT;

/// Estado de infiltración de un punto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InfiltrationState {
    Stateless,
    Horton {
        /// Tiempo equivalente sobre la curva (s).
        tp: f64,
        /// Infiltración acumulada (m), sólo si hay máximo.
        total: f64,
    },
    GreenAmpt {
        imd: f64,
        f: f64,
        fu: f64,
        saturated: bool,
        /// Tiempo hasta considerar un evento nuevo (s).
        t: f64,
    },
    CurveNumber {
        s: f64,
        se: f64,
        p: f64,
        f: f64,
        t: f64,
        rate: f64,
    },
}

impl InfiltrationState {
    pub fn new(m: &InfiltrationModel) -> Self {
        match *m {
            InfiltrationModel::Impervious | InfiltrationModel::Constant { .. } => Self::Stateless,
            InfiltrationModel::Horton { .. } => Self::Horton {
                tp: 0.0,
                total: 0.0,
            },
            InfiltrationModel::GreenAmpt { deficit, .. } => Self::GreenAmpt {
                imd: deficit,
                f: 0.0,
                fu: 0.0,
                saturated: false,
                t: 0.0,
            },
            InfiltrationModel::CurveNumber { cn, .. } => {
                let s = smax(cn);
                Self::CurveNumber {
                    s,
                    se: s,
                    p: 0.0,
                    f: 0.0,
                    t: 0.0,
                    rate: 0.0,
                }
            }
        }
    }

    /// Avanza `dt` segundos con lluvia `rain` (m/s) y lámina `depth` (m) al
    /// inicio del paso. Devuelve la tasa infiltrada (m/s), que nunca supera
    /// el agua disponible `rain + depth/dt`.
    pub fn step(&mut self, m: &InfiltrationModel, dt: f64, rain: f64, depth: f64) -> f64 {
        debug_assert!(dt > 0.0 && rain >= 0.0 && depth >= 0.0);
        let avail = rain + depth / dt;
        let rate = match (self, *m) {
            (_, InfiltrationModel::Impervious) => 0.0,
            (_, InfiltrationModel::Constant { rate_m_s }) => rate_m_s,
            (
                Self::Horton { tp, total },
                InfiltrationModel::Horton {
                    f0_m_s,
                    fmin_m_s,
                    decay_1_s,
                    dry_time_s,
                    max_total_m,
                },
            ) => horton(
                tp,
                total,
                [f0_m_s, fmin_m_s, decay_1_s, dry_time_s],
                max_total_m,
                dt,
                avail,
            ),
            (
                Self::GreenAmpt {
                    imd,
                    f,
                    fu,
                    saturated,
                    t,
                },
                InfiltrationModel::GreenAmpt {
                    suction_m,
                    ks_m_s,
                    deficit,
                },
            ) => GreenAmpt {
                imd,
                f,
                fu,
                saturated,
                t,
                suction: suction_m,
                ks: ks_m_s,
                deficit,
            }
            .step(dt, avail, depth),
            (
                state @ Self::CurveNumber { .. },
                InfiltrationModel::CurveNumber { cn, dry_time_s },
            ) => curve_number(state, cn, dry_time_s, dt, rain, depth),
            _ => panic!("el estado de infiltración no corresponde al modelo"),
        };
        rate.clamp(0.0, avail)
    }
}

fn horton(
    tp: &mut f64,
    total: &mut f64,
    [f0, fmin, kd, dry]: [f64; 4],
    fmax: Option<f64>,
    dt: f64,
    fa: f64,
) -> f64 {
    let df = f0 - fmin;
    if df == 0.0 || kd == 0.0 {
        return f0;
    }
    let cum = |t: f64| fmin * t + df / kd * (1.0 - (-kd * t).exp());
    if fa <= ZERO_RATE {
        // Recuperación de capacidad.
        let kr = -(0.02f64.ln()) / dry.max(1e-6 * 86_400.0);
        let wet = (1.0 - (-kd * *tp).exp()) * (-kr * dt).exp();
        // Con un paso minúsculo `wet` redondea a 1: el logaritmo daría infinito.
        *tp = -(1.0 - wet).max(f64::EPSILON).ln() / kd;
        if fmax.is_some() {
            *total = cum(*tp);
        }
        return 0.0;
    }
    let start = cum(*tp);
    let t1 = *tp + dt;
    let mut fp = ((cum(t1) - start) / dt).max(fmin);
    let limited = fp >= fa;
    fp = fp.min(fa);
    if t1 > 16.0 / kd || !limited {
        *tp = t1;
    } else {
        // Limitada por el agua disponible: tiempo equivalente por Newton.
        let target = start + fp * dt;
        let mut t = *tp + dt / 2.0;
        for _ in 0..20 {
            let r = (cum(t) - target) / (fmin + df * (-kd * t).exp());
            t -= r;
            if r.abs() <= 1e-6 * dt {
                break;
            }
        }
        *tp = t.max(0.0);
    }
    if let Some(max) = fmax {
        if *total + fp * dt > max {
            fp = ((max - *total) / dt).max(0.0);
        }
        *total += fp * dt;
    }
    fp
}

struct GreenAmpt<'a> {
    imd: &'a mut f64,
    f: &'a mut f64,
    fu: &'a mut f64,
    saturated: &'a mut bool,
    t: &'a mut f64,
    suction: f64,
    ks: f64,
    deficit: f64,
}

impl GreenAmpt<'_> {
    /// Espesor de la zona superior (Mein): `4·√Ks` in, con Ks en in/h.
    /// Devuelto en pies porque las constantes empíricas de SWMM lo usan así.
    fn upper_zone_ft(&self) -> f64 {
        4.0 * (self.ks / 0.0254 * 3600.0).sqrt() / 12.0
    }

    fn add(&mut self, df: f64, fumax: f64) {
        *self.f += df;
        *self.fu = (*self.fu + df).min(fumax);
    }

    fn step(mut self, dt: f64, ia: f64, depth: f64) -> f64 {
        let lu_ft = self.upper_zone_ft();
        let lu = lu_ft * FT;
        let fumax = self.deficit * lu;
        *self.t -= dt;
        if *self.saturated {
            return self.saturated_step(dt, ia, depth, lu_ft, fumax);
        }
        if ia < ZERO_RATE {
            if *self.fu <= 0.0 {
                return 0.0;
            }
            let df = lu_ft / 90_000.0 * fumax * dt;
            *self.f -= df;
            *self.fu -= df;
            if *self.fu <= 0.0 {
                *self.fu = 0.0;
                *self.f = 0.0;
                *self.imd = self.deficit;
            } else if *self.t <= 0.0 {
                *self.imd = (fumax - *self.fu) / lu;
                *self.f = 0.0;
            }
            return 0.0;
        }
        if ia <= self.ks {
            self.add(ia * dt, fumax);
            if *self.t <= 0.0 {
                *self.imd = (fumax - *self.fu) / lu;
                *self.f = 0.0;
            }
            return ia;
        }
        *self.t = 5400.0 / lu_ft;
        // Volumen que satura la superficie.
        let fs = self.ks * (self.suction + depth) * *self.imd / (ia - self.ks);
        if *self.f > fs {
            *self.saturated = true;
            return self.saturated_step(dt, ia, depth, lu_ft, fumax);
        }
        if *self.f + ia * dt < fs {
            self.add(ia * dt, fumax);
            return ia;
        }
        // Se satura dentro del paso.
        let ts = (dt - (fs - *self.f) / ia).max(0.0);
        let c1 = (self.suction + depth) * *self.imd;
        let f2 = green_ampt_volume(fs, c1, self.ks, ts).min(fs + ia * ts);
        let df = f2 - *self.f;
        self.add(df, fumax);
        *self.saturated = true;
        df / dt
    }

    fn saturated_step(&mut self, dt: f64, ia: f64, depth: f64, lu_ft: f64, fumax: f64) -> f64 {
        if ia < ZERO_RATE {
            return 0.0;
        }
        *self.t = 5400.0 / lu_ft;
        let c1 = (self.suction + depth) * *self.imd;
        let mut df = green_ampt_volume(*self.f, c1, self.ks, dt) - *self.f;
        if df > ia * dt {
            df = ia * dt;
            *self.saturated = false;
        }
        self.add(df, fumax);
        df / dt
    }
}

/// Volumen acumulado tras `ts` segundos con superficie saturada:
/// `F2 − F1 − c1·ln((F2+c1)/(F1+c1)) = Ks·ts`.
///
/// Usa la misma resolución que SWMM (forma directa en pasos < 10 s, Newton
/// desde F1 con tolerancia 1e-5 ft ≈ 0,003 mm) para dar sus mismos números.
/// Resolver con tolerancia 1e-12 m da hasta 0,02 mm menos en los casos de
/// `swmm_oracle.rs`: 0,5 % cuando el total infiltrado es de sólo 4 mm.
fn green_ampt_volume(f1: f64, c1: f64, ks: f64, ts: f64) -> f64 {
    let min = f1 + ks * ts;
    if c1 <= 0.0 {
        return min;
    }
    if ts < 10.0 && f1 > 0.01 * c1 {
        return (f1 + ks * (1.0 + c1 / f1) * ts).max(min);
    }
    let mut f2 = f1;
    for _ in 0..20 {
        let g = f2 - f1 - c1 * ((f2 + c1) / (f1 + c1)).ln() - ks * ts;
        let d = g / (1.0 - c1 / (f2 + c1));
        if d.abs() < 1e-5 * FT {
            return f2.max(min);
        }
        f2 -= d;
    }
    min
}

fn smax(cn: f64) -> f64 {
    (1000.0 / cn - 10.0) * 0.0254
}

fn curve_number(
    st: &mut InfiltrationState,
    cn: f64,
    dry: f64,
    dt: f64,
    rain: f64,
    depth: f64,
) -> f64 {
    let InfiltrationState::CurveNumber {
        s,
        se,
        p,
        f,
        t,
        rate,
    } = st
    else {
        unreachable!("verificado por quien llama")
    };
    let mut f1 = 0.0;
    if rain > ZERO_RATE {
        if *t >= 0.06 * dry {
            *p = 0.0;
            *f = 0.0;
            *se = *s;
        }
        *t = 0.0;
        *p += rain * dt;
        let cum = *p * (1.0 - *p / (*p + *se));
        if *s > 0.0 {
            f1 = ((cum - *f) / dt).max(0.0);
        }
    } else if depth > MIN_DEPTH && *s > 0.0 {
        f1 = rate.min(*s / dt);
    } else {
        *t += dt;
    }
    if f1 > 0.0 {
        f1 = f1.min(rain + depth / dt);
        *f += f1 * dt;
        *s = (*s - f1 * dt).max(0.0);
    } else {
        let m = smax(cn);
        *s = (*s + m * dt / dry).min(m);
    }
    *rate = f1;
    f1
}
