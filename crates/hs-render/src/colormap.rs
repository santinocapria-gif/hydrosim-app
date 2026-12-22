//! Escalas de color: relieve en tonos sobrios, sin arcoíris, y agua en un solo tono.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colormap_endpoints_and_nan() {
        assert_eq!(sample(&HYPSOMETRIC, 0.0), HYPSOMETRIC[0].1);
        assert_eq!(sample(&HYPSOMETRIC, 1.0), HYPSOMETRIC[4].1);
        assert_eq!(sample(&HYPSOMETRIC, f32::NAN), HYPSOMETRIC[0].1);
    }
}
