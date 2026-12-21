//! Caudal por una boca entre la superficie y un nodo.
//!
//! Captación en punto bajo de FHWA HEC-22 (*Urban Drainage Design Manual*),
//! con las mismas ecuaciones y coeficientes que usa SWMM 5.2 (`inlet.c`):
//! vertedero con lámina baja y orificio con lámina alta. El modelo 2D ya da el
//! tirante sobre la boca, así que no se usan las fórmulas de eficiencia en
//! pendiente.
//!
//! Con el nodo en carga, la diferencia de niveles reemplaza al tirante en el
//! orificio (`√(ΔH/d)`). Es una aproximación: HEC-22 no cubre bocas ahogadas.

use hs_model::network::InletKind;
use hs_surface::G;

/// Vertedero: 3,0 pie^½/s (HEC-22 ec. 4-26 y 4-30) en m^½/s.
pub const WEIR: f64 = 3.0 * 0.552_086_949_673_690_4;
/// Orificio (HEC-22 ec. 4-27 y 4-31a).
pub const ORIFICE: f64 = 0.67;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opening {
    /// Longitud de vertedero (m).
    pub length: f64,
    /// Área libre (m²).
    pub area: f64,
    /// Altura de la boca si es vertical (m).
    pub height: Option<f64>,
    /// Si el agua de la superficie puede entrar.
    pub intake: bool,
}

impl Opening {
    pub fn inlet(kind: &InletKind, clogging: f64) -> Self {
        let free = 1.0 - clogging;
        match *kind {
            InletKind::Grate {
                length,
                width,
                open_fraction,
                curb,
            } => Self {
                length: free
                    * if curb {
                        length + 2.0 * width
                    } else {
                        2.0 * (length + width)
                    },
                area: free * length * width * open_fraction,
                height: None,
                intake: true,
            },
            InletKind::Curb { length, height } => Self {
                length: free * length,
                area: free * length * height,
                height: Some(height),
                intake: true,
            },
        }
    }

    /// Boca circular de una cámara.
    pub fn round(diameter: f64, intake: bool) -> Self {
        Self {
            length: std::f64::consts::PI * diameter,
            area: std::f64::consts::PI * diameter * diameter / 4.0,
            height: None,
            intake,
        }
    }

    /// Caudal con un tirante `d` y el otro lado sin agua (m³/s).
    pub fn free_flow(&self, d: f64) -> f64 {
        if d <= 0.0 {
            return 0.0;
        }
        let weir = |d: f64| WEIR * self.length * d * d.sqrt();
        let orifice = |d: f64| ORIFICE * self.area * (2.0 * G * d).sqrt();
        match self.height {
            None => weir(d).min(orifice(d)),
            // Entre `h` y 1,4 `h` HEC-22 no define: se interpola, como SWMM.
            Some(h) => {
                let full = 1.4 * h;
                if d <= h {
                    weir(d)
                } else if d >= full {
                    orifice(d - 0.5 * h)
                } else {
                    let r = (d - h) / (full - h);
                    (1.0 - r) * weir(h) + r * orifice(full - 0.5 * h)
                }
            }
        }
    }

    /// Caudal hacia la red (positivo) o hacia la superficie (negativo).
    /// `crest` es la cota de la boca; `surface`, la del agua en superficie
    /// (igual a `crest` si está seca); `head`, la carga del nodo.
    pub fn discharge(&self, crest: f64, surface: f64, head: f64) -> f64 {
        let (up, down) = (surface.max(head), surface.min(head).max(crest));
        if up <= down {
            return 0.0;
        }
        let q = self.free_flow(up - crest) * ((up - down) / (up - crest)).sqrt();
        if head > surface {
            -q
        } else if self.intake {
            q
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grate() -> Opening {
        Opening::inlet(
            &InletKind::Grate {
                length: 1.0,
                width: 0.5,
                open_fraction: 0.5,
                curb: true,
            },
            0.0,
        )
    }

    #[test]
    fn matches_hec22_by_hand() {
        assert!((WEIR - 3.0 * 0.3048f64.sqrt()).abs() < 1e-12);
        let g = grate();
        // P = 1 + 2·0,5 = 2 m; A = 0,25 m².
        assert!((g.free_flow(0.05) - 1.65626 * 2.0 * 0.05f64.powf(1.5)).abs() < 1e-6);
        assert!((g.free_flow(0.5) - 0.67 * 0.25 * (2.0 * 9.80665 * 0.5f64).sqrt()).abs() < 1e-9);
        let c = Opening::inlet(
            &InletKind::Curb {
                length: 2.0,
                height: 0.15,
            },
            0.0,
        );
        assert!((c.free_flow(0.1) - 1.65626 * 2.0 * 0.1f64.powf(1.5)).abs() < 1e-6);
        assert!((c.free_flow(0.3) - 0.67 * 0.3 * (2.0 * 9.80665 * 0.225f64).sqrt()).abs() < 1e-9);
    }

    #[test]
    fn is_continuous_monotonic_and_changes_sign_with_the_head() {
        let curb = Opening::inlet(
            &InletKind::Curb {
                length: 1.0,
                height: 0.15,
            },
            0.0,
        );
        for o in [grate(), curb, Opening::round(0.6, true)] {
            let mut last = 0.0;
            for k in 0..2000 {
                let q = o.free_flow(k as f64 * 0.0005);
                assert!(q >= last && q - last < 0.01, "{q} {last}");
                last = q;
            }
            // El nodo sube desde muy abajo hasta pasar el nivel exterior.
            let mut last = o.discharge(10.0, 10.3, 5.0);
            assert!((last - o.free_flow(0.3)).abs() < 1e-12);
            for k in 0..=800 {
                let q = o.discharge(10.0, 10.3, 9.9 + k as f64 * 0.001);
                assert!(q <= last + 1e-15 && last - q < 0.05);
                last = q;
            }
            assert_eq!(o.discharge(10.0, 10.3, 10.3), 0.0);
            assert!(last < 0.0);
        }
    }

    #[test]
    fn clogging_and_lids() {
        let k = InletKind::Curb {
            length: 1.0,
            height: 0.1,
        };
        assert_eq!(Opening::inlet(&k, 1.0).discharge(0.0, 1.0, -1.0), 0.0);
        let half = Opening::inlet(&k, 0.5).free_flow(0.05);
        assert!((half / Opening::inlet(&k, 0.0).free_flow(0.05) - 0.5).abs() < 1e-12);
        let lid = Opening::round(0.6, false);
        assert_eq!(lid.discharge(0.0, 0.5, -1.0), 0.0);
        assert!(lid.discharge(0.0, 0.0, 0.5) < 0.0);
    }
}
