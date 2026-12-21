//! Compara la infiltración con EPA SWMM 5.2.4 sobre una subcuenca permeable
//! cuya capacidad de depresiones es enorme: nada escurre y la lámina
//! evoluciona sólo por lluvia menos infiltración.

use hs_hydrology::infiltration::InfiltrationState;
use hs_model::hydrology::{InfiltrationModel, MM, MM_H};
use hs_network::SwmmEngine;

const DT: f64 = 60.0;
/// Se compara con el agua aún encharcada y tras secado y segundo evento.
const ENDS_MIN: [usize; 3] = [30, 45, 720];

/// Intensidad (mm/h) cada 5 min: dos eventos separados por horas secas.
fn rain(k: usize) -> f64 {
    const A: [f64; 9] = [10.0, 30.0, 60.0, 90.0, 45.0, 20.0, 10.0, 5.0, 2.0];
    const B: [f64; 5] = [20.0, 80.0, 50.0, 25.0, 5.0];
    match k {
        1..=9 => A[k - 1],
        96..=100 => B[k - 96],
        _ => 0.0,
    }
}

fn inp(section: &str, params: &str, end: usize) -> String {
    let mut ts = String::new();
    for k in 0..144 {
        ts += &format!("R {}:{:02} {}\n", k / 12, (k % 12) * 5, rain(k));
    }
    format!(
        "[OPTIONS]\nFLOW_UNITS CMS\nINFILTRATION {section}\nFLOW_ROUTING KINWAVE\n\
START_DATE 01/01/2026\nSTART_TIME 00:00:00\nREPORT_START_DATE 01/01/2026\nREPORT_START_TIME 00:00:00\n\
END_DATE 01/01/2026\nEND_TIME {:02}:{:02}:00\nDRY_STEP 00:01:00\nWET_STEP 00:01:00\n\
REPORT_STEP 00:05:00\nROUTING_STEP 60\n\
[RAINGAGES]\nP INTENSITY 0:05 1.0 TIMESERIES R\n\
[SUBCATCHMENTS]\nS P O 1000 0 1000 1 0\n\
[SUBAREAS]\nS 0.01 0.1 0 100000 0 OUTLET\n\
[INFILTRATION]\nS {params}\n\
[OUTFALLS]\nO 0 FREE NO\n\
[TIMESERIES]\n{ts}\
[REPORT]\nSUBCATCHMENTS ALL\n",
        end / 60,
        end % 60
    )
}

/// Infiltración total (mm) del balance de escorrentía del informe de SWMM.
fn swmm_infiltration(section: &str, params: &str, end: usize) -> f64 {
    let d = tempfile::tempdir().unwrap();
    let f = |n: &str| d.path().join(n);
    std::fs::write(f("a.inp"), inp(section, params, end)).unwrap();
    let mut e = SwmmEngine::open(&f("a.inp"), &f("a.rpt"), &f("a.out")).unwrap();
    e.start(true).unwrap();
    while e.step().unwrap().is_some() {}
    let mb = e.end().unwrap();
    assert!(mb.runoff_pct.abs() < 0.01, "continuidad {}", mb.runoff_pct);
    e.report().unwrap();
    drop(e);
    let rpt = std::fs::read_to_string(f("a.rpt")).unwrap();
    let line = rpt
        .lines()
        .find(|l| l.contains("Infiltration Loss"))
        .expect("el informe trae la infiltración");
    line.split_whitespace().last().unwrap().parse().unwrap()
}

fn ours(m: &InfiltrationModel, end: usize) -> f64 {
    m.validate().unwrap();
    let mut st = InfiltrationState::new(m);
    let (mut depth, mut total) = (0.0f64, 0.0);
    for k in 0..end {
        let i = rain(k / 5) * MM_H;
        let f = st.step(m, DT, i, depth);
        depth = (depth + (i - f) * DT).max(0.0);
        total += f * DT;
    }
    total / MM
}

/// Un solo test: SWMM admite una instancia por proceso.
#[test]
fn infiltration_matches_swmm() {
    let day = 86_400.0;
    let horton =
        |f0: f64, fmin: f64, k: f64, days: f64, max: Option<f64>| InfiltrationModel::Horton {
            f0_m_s: f0 * MM_H,
            fmin_m_s: fmin * MM_H,
            decay_1_s: k / 3600.0,
            dry_time_s: days * day,
            max_total_m: max.map(|m| m * MM),
        };
    let ga = |s: f64, ks: f64, d: f64| InfiltrationModel::GreenAmpt {
        suction_m: s * MM,
        ks_m_s: ks * MM_H,
        deficit: d,
    };
    let cn = |cn: f64| InfiltrationModel::CurveNumber {
        cn,
        dry_time_s: 7.0 * day,
    };
    let cases = [
        (
            "HORTON",
            "76.2 6.35 4.14 7 0",
            horton(76.2, 6.35, 4.14, 7.0, None),
        ),
        ("HORTON", "40 1 2 3 0", horton(40.0, 1.0, 2.0, 3.0, None)),
        (
            "HORTON",
            "40 1 2 3 15",
            horton(40.0, 1.0, 2.0, 3.0, Some(15.0)),
        ),
        // Constante = Horton con f0 = fmin.
        (
            "HORTON",
            "5 5 0 7 0",
            InfiltrationModel::Constant {
                rate_m_s: 5.0 * MM_H,
            },
        ),
        ("GREEN_AMPT", "110 10.9 0.2", ga(110.0, 10.9, 0.2)),
        ("GREEN_AMPT", "316 0.3 0.2", ga(316.0, 0.3, 0.2)),
        ("GREEN_AMPT", "200 2 0.3", ga(200.0, 2.0, 0.3)),
        ("CURVE_NUMBER", "70 0 7", cn(70.0)),
        ("CURVE_NUMBER", "90 0 7", cn(90.0)),
    ];
    let mut bad = Vec::new();
    let mut discriminating = 0;
    for (section, params, m) in cases {
        for end in ENDS_MIN {
            let (a, b) = (swmm_infiltration(section, params, end), ours(&m, end));
            let rain_mm: f64 = (0..end).map(|t| rain(t / 5) / 60.0).sum();
            let rel = (b - a) / a * 100.0;
            println!(
                "{section:13} {params:20} {end:4} min  lluvia {rain_mm:6.2}  SWMM {a:7.3}  HYDROSIM {b:7.3} mm  {rel:+.4} %"
            );
            discriminating += usize::from(a < 0.98 * rain_mm);
            if rel.abs() > 0.1 {
                bad.push(format!("{section} {params} {end} min: {rel:+.3} %"));
            }
        }
    }
    // Si toda la lluvia infiltra, coincidir no prueba nada.
    assert!(
        discriminating >= 18,
        "sólo {discriminating} casos con excedente"
    );
    assert!(bad.is_empty(), "{bad:?}");
}
