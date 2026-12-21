//! Tablas de referencia: conversión a SI y coherencia física.

use hs_hydrology::reference::{DEPRESSION_STORAGE, OVERLAND_N, SOILS};
use hs_model::hydrology::{InfiltrationModel, MM, MM_H};

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} ≠ {b}");
}

/// Arena: 4,74 in/h = 120,396 mm/h; 1,93 in = 49,022 mm; 0,437 − 0,062.
#[test]
fn sand_in_si_at_field_capacity() {
    let InfiltrationModel::GreenAmpt {
        suction_m,
        ks_m_s,
        deficit,
    } = SOILS[0].green_ampt()
    else {
        panic!("debe ser Green-Ampt");
    };
    close(ks_m_s / MM_H, 120.396);
    close(suction_m / MM, 49.022);
    close(deficit, 0.375);
}

#[test]
fn soils_are_ordered_and_valid() {
    assert_eq!(SOILS.len(), 11);
    for s in SOILS {
        s.green_ampt().validate().unwrap();
        assert!(s.wilting < s.field_capacity && s.field_capacity < s.porosity);
    }
}

#[test]
fn surface_tables_are_plausible() {
    assert_eq!(OVERLAND_N.len(), 18);
    assert!(OVERLAND_N.iter().all(|(_, n)| (0.01..=0.8).contains(n)));
    // 0,05–0,10 in = 1,27–2,54 mm en superficies impermeables.
    let (_, lo, hi) = DEPRESSION_STORAGE[0];
    close(lo, 1.27);
    close(hi, 2.54);
}
