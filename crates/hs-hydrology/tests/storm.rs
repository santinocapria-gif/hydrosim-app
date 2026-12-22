use hs_hydrology::excess::{material_excess, subcatchment_excess};
use hs_hydrology::storm::{Idf, SeriesKind, alternating_blocks, parse_series, uniform};
use hs_model::hydrology::{Cover, InfiltrationModel, MM, MM_H, Material, Subcatchment};
use uuid::Uuid;

fn idf() -> Idf {
    // Parámetros ficticios, sólo para pruebas.
    Idf::Formula {
        a: 1000.0,
        m: 0.2,
        c: 10.0,
        n: 0.8,
    }
}

fn material(infiltration: InfiltrationModel, dep_mm: f64) -> Material {
    Material {
        id: Uuid::new_v4(),
        name: "M".into(),
        manning_n: 0.02,
        depression_m: dep_mm * MM,
        infiltration,
        source: "prueba".into(),
    }
}

#[test]
fn alternating_blocks_match_idf_at_every_duration() {
    let h = alternating_blocks(&idf(), 10.0, 60.0, 5.0, 0.5).unwrap();
    let mm: Vec<f64> = h.intensity_m_s.iter().map(|i| i * 300.0 / MM).collect();
    assert_eq!(mm.len(), 12);
    let mut sorted = mm.clone();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let mut cum = 0.0;
    for (k, b) in sorted.iter().enumerate() {
        cum += b;
        let d = 5.0 * (k + 1) as f64;
        assert!((cum - idf().intensity(d, 10.0).unwrap() * d / 60.0).abs() < 1e-9);
    }
    // Un solo máximo, en la posición pedida, y decreciente hacia los lados.
    let pk = mm.iter().position(|v| *v == sorted[0]).unwrap();
    assert_eq!(pk, 6);
    assert!(mm[..=pk].windows(2).all(|w| w[0] <= w[1]));
    assert!(mm[pk..].windows(2).all(|w| w[0] >= w[1]));
}

#[test]
fn alternating_blocks_with_peak_at_the_ends() {
    let a = alternating_blocks(&idf(), 5.0, 30.0, 5.0, 0.0).unwrap();
    assert!(a.intensity_m_s.windows(2).all(|w| w[0] >= w[1]));
    let b = alternating_blocks(&idf(), 5.0, 30.0, 5.0, 1.0).unwrap();
    assert!(b.intensity_m_s.windows(2).all(|w| w[0] <= w[1]));
    assert!((a.total_depth_m() - b.total_depth_m()).abs() < 1e-15);
    assert!(alternating_blocks(&idf(), 5.0, 31.0, 5.0, 0.5).is_err());
}

#[test]
fn idf_table_interpolates_and_refuses_to_extrapolate() {
    let t = Idf::Table(vec![(10.0, 100.0), (40.0, 50.0)]);
    assert!((t.intensity(10.0, 1.0).unwrap() - 100.0).abs() < 1e-9);
    assert!((t.intensity(40.0, 1.0).unwrap() - 50.0).abs() < 1e-9);
    assert!((t.intensity(20.0, 1.0).unwrap() - 5000f64.sqrt()).abs() < 1e-9);
    assert!(t.intensity(5.0, 1.0).is_err());
}

#[test]
fn series_kinds_agree() {
    let i = parse_series("min;mm/h\n0;12\n10;24\n20;0\n", SeriesKind::IntensityMmH).unwrap();
    let d = parse_series("0 2\n10 4\n20 0", SeriesKind::IncrementalMm).unwrap();
    let c = parse_series("0;0,0\n10;2,0\n20;6,0", SeriesKind::CumulativeMm).unwrap();
    for h in [&i, &d, &c] {
        assert!((h.total_depth_m() - 6.0 * MM).abs() < 1e-12);
        assert!((h.depth_between(300.0, 900.0) - 3.0 * MM).abs() < 1e-12);
    }
    assert!(parse_series("0 1\n5 x", SeriesKind::IntensityMmH).is_err());
    assert!(parse_series("0 1\n5 -2", SeriesKind::IntensityMmH).is_err());
    assert!(parse_series("0 5\n5 2", SeriesKind::CumulativeMm).is_err());
}

/// Verificación a mano: 60 mm en 1 h, tasa constante 20 mm/h, 5 mm de
/// depresiones → infiltra 20, retiene 5, escurre 35 mm.
#[test]
fn excess_by_hand() {
    let h = uniform(60.0, 60.0).unwrap();
    let m = material(
        InfiltrationModel::Constant {
            rate_m_s: 20.0 * MM_H,
        },
        5.0,
    );
    let b = material_excess(&m, &h, 60.0).unwrap();
    assert!((b.infiltration / MM - 20.0).abs() < 1e-9);
    assert!((b.storage / MM - 5.0).abs() < 1e-9);
    assert!((b.excess / MM - 35.0).abs() < 1e-9);

    // 10 000 m², mitad impermeable sin depresiones (60 mm) → 475 m³.
    let imp = material(InfiltrationModel::Impervious, 0.0);
    let s = Subcatchment {
        id: Uuid::new_v4(),
        name: "S".into(),
        area_m2: 10_000.0,
        cover: vec![
            Cover {
                material: m.id,
                fraction: 0.5,
            },
            Cover {
                material: imp.id,
                fraction: 0.5,
            },
        ],
        origin: String::new(),
    };
    let v = subcatchment_excess(&s, &[m, imp], &h, 60.0).unwrap();
    assert!((v.excess - 475.0).abs() < 1e-7);
    assert!(v.error().abs() < 1e-9 * v.rain);
}

/// CN clásico: con Ia = 0, Q = P²/(P+S).
#[test]
fn curve_number_matches_closed_form() {
    let h = alternating_blocks(&idf(), 10.0, 60.0, 5.0, 0.5).unwrap();
    let m = material(
        InfiltrationModel::CurveNumber {
            cn: 80.0,
            dry_time_s: 7.0 * 86400.0,
        },
        0.0,
    );
    let b = material_excess(&m, &h, 60.0).unwrap();
    let (p, s) = (h.total_depth_m(), 0.0635);
    assert!((b.excess - p * p / (p + s)).abs() < 1e-12);
}

#[test]
fn parses_idf_table_with_decimal_comma() {
    use hs_hydrology::storm::parse_idf_table;
    let Idf::Table(t) = parse_idf_table("min;mm/h\n5;120,5\n10;90\n60;40\n").unwrap() else {
        panic!("tabla");
    };
    assert_eq!(t, vec![(5.0, 120.5), (10.0, 90.0), (60.0, 40.0)]);
    // Duraciones desordenadas o una sola fila: se rechaza al ingresar.
    assert!(parse_idf_table("10;90\n5;120\n").is_err());
    assert!(parse_idf_table("10;90\n").is_err());
}

/// Una primera línea mal escrita no es un encabezado, y no se saltea.
#[test]
fn bad_first_line_is_an_error() {
    use hs_hydrology::storm::{SeriesKind, parse_series};
    let k = SeriesKind::IntensityMmH;
    assert!(parse_series("min;mm/h\n0;1\n10;2\n", k).is_ok());
    assert!(parse_series("0;1O\n10;2\n20;1\n", k).is_err());
    assert!(parse_series("0;nan\n10;2\n20;1\n", k).is_err());
}

/// La lámina entre dos instantes es la misma busque donde busque.
#[test]
fn depth_between_any_two_times() {
    use hs_model::hydrology::Hyetograph;
    let h = Hyetograph::new(vec![10.0, 20.0, 50.0], vec![1.0, 2.0]).unwrap();
    for (a, b, d) in [
        (0.0, 5.0, 0.0),
        (0.0, 12.0, 2.0),
        (15.0, 30.0, 25.0),
        (20.0, 50.0, 60.0),
        (45.0, 90.0, 10.0),
        (50.0, 90.0, 0.0),
        (0.0, 90.0, 70.0),
    ] {
        assert_eq!(h.depth_between(a, b), d, "{a}–{b}");
    }
    assert!(Hyetograph::new(vec![-1.0, 1.0], vec![1.0]).is_err());
}
