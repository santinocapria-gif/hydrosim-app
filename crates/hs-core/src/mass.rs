//! Libro de balance de masa (volumen de agua) en f64.
//!
//! Todas las fuentes y sumideros de agua de una simulación se registran aquí.
//! Se usa suma compensada (Neumaier) para que el error de redondeo del propio
//! registro sea despreciable frente al error numérico de los solvers.

use serde::{Deserialize, Serialize};

/// Suma compensada de Neumaier (variante robusta de Kahan).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct NeumaierSum {
    sum: f64,
    comp: f64,
}

impl NeumaierSum {
    pub fn add(&mut self, x: f64) {
        let t = self.sum + x;
        if self.sum.abs() >= x.abs() {
            self.comp += (self.sum - t) + x;
        } else {
            self.comp += (x - t) + self.sum;
        }
        self.sum = t;
    }

    pub fn value(&self) -> f64 {
        self.sum + self.comp
    }
}

/// Términos del balance. Volúmenes en m³, siempre no negativos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MassTerm {
    /// Entrada: precipitación sobre el dominio.
    Precipitation,
    /// Entrada: caudal impuesto en bordes o nodos.
    BoundaryInflow,
    /// Salida: infiltración.
    Infiltration,
    /// Salida: descarga por bordes del dominio 2D o descargas de la red.
    BoundaryOutflow,
    /// Salida: evaporación / otras pérdidas explícitas.
    OtherLoss,
    /// Entrada a la superficie: agua que devuelve la red de drenaje.
    NetworkInflow,
    /// Salida de la superficie: agua que capta la red de drenaje.
    NetworkOutflow,
}

impl MassTerm {
    pub const ALL: [MassTerm; 7] = [
        MassTerm::Precipitation,
        MassTerm::BoundaryInflow,
        MassTerm::Infiltration,
        MassTerm::BoundaryOutflow,
        MassTerm::OtherLoss,
        MassTerm::NetworkInflow,
        MassTerm::NetworkOutflow,
    ];

    pub fn is_inflow(self) -> bool {
        matches!(
            self,
            MassTerm::Precipitation | MassTerm::BoundaryInflow | MassTerm::NetworkInflow
        )
    }
}

/// Libro de balance de volumen.
///
/// Error de balance: `E = V_in - V_out - (S_final - S_inicial)`.
/// Error relativo: `E / max(V_in + S_inicial, ε)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MassLedger {
    initial_storage: f64,
    terms: [NeumaierSum; 7],
}

impl MassLedger {
    pub fn new(initial_storage_m3: f64) -> Self {
        assert!(initial_storage_m3.is_finite() && initial_storage_m3 >= 0.0);
        Self {
            initial_storage: initial_storage_m3,
            terms: [NeumaierSum::default(); 7],
        }
    }

    fn idx(term: MassTerm) -> usize {
        MassTerm::ALL
            .iter()
            .position(|t| *t == term)
            .expect("término conocido")
    }

    /// Registra un volumen (m³). Debe ser finito y no negativo.
    pub fn record(&mut self, term: MassTerm, volume_m3: f64) {
        assert!(
            volume_m3.is_finite() && volume_m3 >= 0.0,
            "volumen inválido en balance: {volume_m3} ({term:?})"
        );
        self.terms[Self::idx(term)].add(volume_m3);
    }

    pub fn total(&self, term: MassTerm) -> f64 {
        self.terms[Self::idx(term)].value()
    }

    pub fn total_inflow(&self) -> f64 {
        MassTerm::ALL
            .iter()
            .filter(|t| t.is_inflow())
            .map(|t| self.total(*t))
            .sum()
    }

    pub fn total_outflow(&self) -> f64 {
        MassTerm::ALL
            .iter()
            .filter(|t| !t.is_inflow())
            .map(|t| self.total(*t))
            .sum()
    }

    /// Error absoluto de balance (m³) dado el almacenamiento actual.
    pub fn error(&self, current_storage_m3: f64) -> f64 {
        self.total_inflow() - self.total_outflow() - (current_storage_m3 - self.initial_storage)
    }

    /// Error relativo de balance (adimensional).
    pub fn relative_error(&self, current_storage_m3: f64) -> f64 {
        let reference = (self.total_inflow() + self.initial_storage).max(f64::MIN_POSITIVE);
        self.error(current_storage_m3) / reference
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neumaier_recovers_small_terms() {
        let mut s = NeumaierSum::default();
        s.add(1.0e16);
        for _ in 0..1000 {
            s.add(1.0);
        }
        s.add(-1.0e16);
        assert_eq!(s.value(), 1000.0);
    }

    #[test]
    fn closed_balance_has_zero_error() {
        let mut l = MassLedger::new(10.0);
        l.record(MassTerm::Precipitation, 100.0);
        l.record(MassTerm::Infiltration, 30.0);
        l.record(MassTerm::BoundaryOutflow, 20.0);
        // almacenamiento final = 10 + 100 - 50 = 60
        assert!(l.error(60.0).abs() < 1e-12);
        assert!(l.relative_error(60.0).abs() < 1e-12);
    }

    #[test]
    fn detects_mass_creation() {
        let mut l = MassLedger::new(0.0);
        l.record(MassTerm::Precipitation, 100.0);
        // el solver "creó" 1 m³
        assert!((l.error(101.0) + 1.0).abs() < 1e-12);
        assert!((l.relative_error(101.0) + 0.01).abs() < 1e-12);
    }

    #[test]
    #[should_panic]
    fn rejects_negative_volume() {
        MassLedger::new(0.0).record(MassTerm::Precipitation, -1.0);
    }
}
