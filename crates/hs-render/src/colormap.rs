//! Escalas de color. Hipsométrica sobria (sin arcoíris), monótona en luminancia.

/// Paradas (t, [r,g,b]) lineales en sRGB 0..1.
pub const HYPSOMETRIC: [(f32, [f32; 3]); 5] = [
    (0.00, [0.20, 0.33, 0.26]),
    (0.25, [0.42, 0.52, 0.33]),
    (0.50, [0.69, 0.66, 0.46]),
    (0.75, [0.63, 0.52, 0.40]),
    (1.00, [0.88, 0.86, 0.83]),
];

/// Secuencial azul de un solo tono, de claro a oscuro, para magnitudes del agua.
pub const WATER: [(f32, [f32; 3]); 7] = [
    (0.0, [0.800, 0.890, 0.992]),
    (0.167, [0.616, 0.784, 0.969]),
    (0.333, [0.416, 0.671, 0.945]),
    (0.5, [0.200, 0.549, 0.929]),
    (0.667, [0.137, 0.439, 0.804]),
    (0.833, [0.090, 0.341, 0.675]),
    (1.0, [0.055, 0.239, 0.494]),
];

pub fn sample(stops: &[(f32, [f32; 3])], t: f32) -> [f32; 3] {
    let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let u = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
            return [
                c0[0] + (c1[0] - c0[0]) * u,
                c0[1] + (c1[1] - c0[1]) * u,
                c0[2] + (c1[2] - c0[2]) * u,
            ];
        }
    }
    stops[stops.len() - 1].1
}

/// Sombreado de relieve (Horn 1981), azimut 315°, altura 45°. Devuelve 0..1.
/// `NaN` en vecinos se trata replicando el valor central.
pub fn hillshade(z: [[f32; 3]; 3], cell: f64, exaggeration: f64) -> f32 {
    let c = z[1][1];
    let g = |v: f32| if v.is_nan() { c } else { v } as f64;
    let (a, b, cc) = (g(z[0][0]), g(z[0][1]), g(z[0][2]));
    let (d, f) = (g(z[1][0]), g(z[1][2]));
    let (gg, h, i) = (g(z[2][0]), g(z[2][1]), g(z[2][2]));
    let dzdx = ((cc + 2.0 * f + i) - (a + 2.0 * d + gg)) / (8.0 * cell) * exaggeration;
    let dzdy = ((gg + 2.0 * h + i) - (a + 2.0 * b + cc)) / (8.0 * cell) * exaggeration;
    let slope = (dzdx * dzdx + dzdy * dzdy).sqrt().atan();
    let aspect = dzdy.atan2(-dzdx);
    let zen = (90f64 - 45.0).to_radians();
    let az = (360.0 - 315.0 + 90.0f64).to_radians();
    let v = zen.cos() * slope.cos() + zen.sin() * slope.sin() * (az - aspect).cos();
    v.clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colormap_endpoints_and_nan() {
        assert_eq!(sample(&HYPSOMETRIC, 0.0), HYPSOMETRIC[0].1);
        assert_eq!(sample(&HYPSOMETRIC, 1.0), HYPSOMETRIC[4].1);
        assert_eq!(sample(&HYPSOMETRIC, f32::NAN), HYPSOMETRIC[0].1);
    }

    #[test]
    fn flat_hillshade_equals_sun_elevation_cosine() {
        let v = hillshade([[1.0; 3]; 3], 1.0, 1.0);
        assert!((v as f64 - 45f64.to_radians().sin()).abs() < 1e-6);
    }
}
