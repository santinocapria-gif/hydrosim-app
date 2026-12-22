//! Los casos cortos de la batería, como prueba de regresión.
//!
//! Van en un solo test, uno tras otro: SWMM admite una simulación por proceso.
//! Los casos largos y los que necesitan descargas corren con
//! `hydrosim-validate`.

use hs_validation::CASES;

#[test]
fn quick_cases_pass() {
    hs_gis::init();
    let mut failed = Vec::new();
    for c in CASES.iter().filter(|c| c.quick) {
        let o = (c.run)().unwrap_or_else(|e| panic!("{}: {e:#}", c.id));
        for k in o.checks.iter().filter(|k| !k.ok) {
            failed.push(format!(
                "{}: {}: {} (límite: {})",
                c.id, k.what, k.value, k.limit
            ));
        }
        if !o.conserves() {
            failed.push(format!("{}: error de volumen {:?}", c.id, o.mass));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
