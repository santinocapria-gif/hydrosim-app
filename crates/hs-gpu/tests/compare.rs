//! La placa de video contra el solver de CPU, que es el validado. Sin
//! adaptador gráfico los tests se omiten.

use hs_core::mass::MassTerm;
use hs_gpu::Device;
use hs_hydrology::storm::uniform;
use hs_mesh::{Grid, Side};
use hs_model::hydrology::{Hyetograph, InfiltrationModel, MM, MM_H};
use hs_model::surface::RatingCurve;
use hs_surface::{Boundary, Order, Params, Solver, SurfaceMaterial, TimeSeries};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Un test a la vez usa la placa, como en la aplicación: una simulación por
/// proceso. Con los seis a la vez, el proceso se cayó en dos corridas de CI en
/// Windows (violación de acceso). La causa no está confirmada: repetido 20
/// veces no volvió a pasar.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static CARD: Mutex<()> = Mutex::new(());
    CARD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn accelerate(s: &mut Solver) -> bool {
    match Device::open() {
        Ok(d) => {
            s.accelerate(|setup| Ok(Box::new(d.solver(setup)?)))
                .unwrap();
            true
        }
        Err(e) => {
            eprintln!("test omitido: {e}");
            false
        }
    }
}

const IMPERVIOUS: SurfaceMaterial = SurfaceMaterial {
    infiltration: InfiltrationModel::Impervious,
    depression_m: 0.0,
};

struct Case {
    g: Grid,
    boundaries: Vec<Boundary>,
    materials: Vec<SurfaceMaterial>,
    rain: Option<Hyetograph>,
}

impl Case {
    fn solver(&self) -> Solver {
        Solver::new(
            &self.g,
            Params::default(),
            self.boundaries.clone(),
            self.materials.clone(),
            self.rain.clone(),
        )
        .unwrap()
    }
}

fn series(points: &[(f64, f64)]) -> TimeSeries {
    TimeSeries::new(points.to_vec()).unwrap()
}

/// Terreno rugoso con lluvia, infiltración, obstáculos y los cinco tipos de
/// borde.
fn everything() -> Case {
    let mut g = Grid::rectangular(60, 50, 2.0, 0.05, |x, y| {
        100.0 - 0.01 * x + 0.3 * (0.35 * x).sin() * (0.5 * y).cos()
    });
    for c in [812, 813, 872, 873, 1200, 2411] {
        g.active[c] = false;
    }
    for c in 0..g.len() {
        g.material[c] = u16::from(c % 3 == 0);
    }
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 2);
    g.set_side(Side::North, 3);
    for f in &mut g.faces {
        let row = f.cell as usize / 60;
        f.boundary = match f.boundary {
            0 if row < 25 => 1,
            2 if row < 20 => 4,
            b => b,
        };
    }
    Case {
        g,
        boundaries: vec![
            Boundary::Discharge(series(&[(0.0, 0.0), (300.0, 1.5), (900.0, 0.2)])),
            Boundary::Stage(series(&[(0.0, 99.9), (400.0, 100.4), (1200.0, 99.8)])),
            Boundary::FreeFall,
            Boundary::NormalDepth { slope: 0.01 },
            Boundary::Rating(RatingCurve {
                points: vec![(98.8, 0.0), (99.2, 0.4), (99.8, 2.0)],
            }),
        ],
        materials: vec![
            IMPERVIOUS,
            SurfaceMaterial {
                infiltration: InfiltrationModel::GreenAmpt {
                    suction_m: 0.1,
                    ks_m_s: 10.0 * MM_H,
                    deficit: 0.2,
                },
                depression_m: 3.0 * MM,
            },
        ],
        rain: Some(uniform(60.0, 10.0).unwrap()),
    }
}

/// Diferencia cuadrática media y máxima.
fn differences(a: impl Iterator<Item = f64>, b: impl Iterator<Item = f64>) -> (f64, f64) {
    let (mut sum, mut top, mut n) = (0.0, 0.0f64, 0u32);
    for (a, b) in a.zip(b) {
        let d = (a - b).abs();
        assert!(d.is_finite(), "{a} {b}");
        sum += d * d;
        top = top.max(d);
        n += 1;
    }
    ((sum / f64::from(n)).sqrt(), top)
}

/// Mismo esquema en f32: las diferencias tienen que ser de redondeo y el
/// volumen, exacto.
#[test]
fn same_result_as_the_cpu_with_everything_on() {
    let _card = one_at_a_time();
    let case = everything();
    let (mut cpu, mut gpu) = (case.solver(), case.solver());
    if !accelerate(&mut gpu) {
        return;
    }
    let n = case.g.len();
    for t in [200.0, 600.0, 1500.0] {
        cpu.run_until(t);
        gpu.run_until(t);
        gpu.health().unwrap();
        let error = gpu.ledger().relative_error(gpu.storage());
        let depth = differences((0..n).map(|c| cpu.depth(c)), (0..n).map(|c| gpu.depth(c)));
        let speed = differences((0..n).map(|c| cpu.speed(c)), (0..n).map(|c| gpu.speed(c)));
        println!(
            "t = {t}: balance {error:e}; tirante {depth:?} m; velocidad {speed:?} m/s; pasos {} y {}",
            cpu.diagnostics().steps,
            gpu.diagnostics().steps
        );
        assert!(error.abs() < 1e-9);
        assert!(depth.0 < 5e-4 && depth.1 < 1e-2);
        assert!(speed.0 < 1e-2);
        for b in 0..case.boundaries.len() {
            let (a, b) = (cpu.boundary_volume(b), gpu.boundary_volume(b));
            println!("  borde: {a:?} {b:?} m³");
            // Respecto de todo lo que cruzó: en un borde de nivel casi en
            // equilibrio, cuánto entra y sale en cada vaivén es ruido.
            let crossed = (a[0] + a[1]).max(1.0);
            assert!((a[0] - b[0]).abs() < 1e-3 * crossed);
            assert!((a[1] - b[1]).abs() < 1e-3 * crossed);
        }
    }
    for (a, b, limit) in [
        (&cpu.extremes().depth, &gpu.extremes().depth, 5e-4),
        (&cpu.extremes().speed, &gpu.extremes().speed, 1e-2),
        (
            &cpu.extremes().depth_speed,
            &gpu.extremes().depth_speed,
            5e-3,
        ),
        (&cpu.extremes().froude, &gpu.extremes().froude, 1e-2),
    ] {
        let d = differences(a.iter().copied(), b.iter().copied());
        println!("máximos {d:?}");
        assert!(d.0 < limit);
    }
    let same = (0..n)
        .filter(|c| {
            let (a, b) = (cpu.extremes().arrival[*c], gpu.extremes().arrival[*c]);
            // Se registra al terminar un paso, y con el terreno casi seco los
            // pasos son de varios segundos.
            a.is_nan() == b.is_nan() && (a.is_nan() || (a - b).abs() < 5.0)
        })
        .count();
    println!("llegada igual en {same} de {n} celdas");
    assert!(same as f64 > 0.99 * n as f64);
}

/// Un lago sobre fondo irregular, a 2000 m de altura, sigue quieto.
#[test]
fn lake_at_rest_stays_at_rest() {
    let _card = one_at_a_time();
    let g = Grid::rectangular(70, 9, 1.0, 0.02, |x, y| {
        2000.0 + 1.5 * (0.7 * x).sin() * (0.9 * y).cos() + 0.02 * x
    });
    let mut s = Solver::new(&g, Params::default(), vec![], vec![IMPERVIOUS], None).unwrap();
    s.set_state(|c| [(2000.6 - g.z[c]).max(0.0), 0.0, 0.0]);
    if !accelerate(&mut s) {
        return;
    }
    let before: Vec<f64> = (0..g.len()).map(|c| s.free_depth(c)).collect();
    s.run_until(600.0);
    s.health().unwrap();
    let top = s.extremes().speed.iter().copied().fold(0.0, f64::max);
    let (_, moved) = differences(before.into_iter(), (0..g.len()).map(|c| s.free_depth(c)));
    println!("velocidad máxima {top:e} m/s, tirante {moved:e} m");
    // Medio punto de una unidad de tirante basta para que algo se mueva.
    assert!(top < 1e-3 && moved < 1e-5);
}

/// Rotura de presa sobre lecho seco: el frente avanza igual.
#[test]
fn dam_break_on_dry_bed() {
    let _card = one_at_a_time();
    let g = Grid::rectangular(400, 3, 1.0, 0.0, |_, _| 0.0);
    let make = || {
        let mut s = Solver::new(&g, Params::default(), vec![], vec![IMPERVIOUS], None).unwrap();
        s.set_state(|c| [if c % 400 < 200 { 2.0 } else { 0.0 }, 0.0, 0.0]);
        s
    };
    let (mut cpu, mut gpu) = (make(), make());
    if !accelerate(&mut gpu) {
        return;
    }
    cpu.run_until(12.0);
    gpu.run_until(12.0);
    gpu.health().unwrap();
    let d = differences(
        (0..g.len()).map(|c| cpu.depth(c)),
        (0..g.len()).map(|c| gpu.depth(c)),
    );
    println!("{d:?}");
    assert!(d.1 < 1e-3);
    assert_eq!(gpu.ledger().total(MassTerm::BoundaryOutflow), 0.0);
    assert!((gpu.storage() - 1200.0).abs() < 1e-9);
}

/// Los intercambios con la red de drenaje dan lo mismo y no pierden volumen,
/// se vigilen las celdas o no.
#[test]
fn exchanges_are_exact_and_agree_with_the_cpu() {
    let _card = one_at_a_time();
    let g = Grid::rectangular(40, 40, 1.0, 0.02, |x, y| 0.01 * (x + y));
    let run = |device: bool, watch: bool| {
        let mut s = Solver::new(&g, Params::default(), vec![], vec![IMPERVIOUS], None).unwrap();
        s.set_state(|_| [0.05, 0.0, 0.0]);
        if device && !accelerate(&mut s) {
            return None;
        }
        if watch {
            s.watch(&[820, 0, 820]);
        }
        let mut applied = [0.0; 2];
        while s.time() < 60.0 {
            let dt = s.step(60.0 - s.time());
            applied[0] += s.exchange(820, -0.02 * dt);
            applied[1] += s.exchange(0, 0.03 * dt);
        }
        s.sync();
        s.health().unwrap();
        assert!(s.ledger().relative_error(s.storage()).abs() < 1e-10);
        Some((s, applied))
    };
    let (cpu, a) = run(false, false).unwrap();
    for watch in [true, false] {
        let Some((gpu, b)) = run(true, watch) else {
            return;
        };
        let d = differences(
            (0..g.len()).map(|c| cpu.depth(c)),
            (0..g.len()).map(|c| gpu.depth(c)),
        );
        println!("{a:?} {b:?} {d:?}");
        assert!((a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3);
        assert!(d.0 < 1e-4);
    }
}

#[test]
fn rejects_what_it_cannot_do() {
    let _card = one_at_a_time();
    let Ok(d) = Device::open() else { return };
    let g = Grid::rectangular(8, 8, 1.0, 0.02, |_, _| 0.0);
    let p = Params {
        order: Order::First,
        ..Default::default()
    };
    let mut s = Solver::new(&g, p, vec![], vec![IMPERVIOUS], None).unwrap();
    assert!(
        s.accelerate(|setup| Ok(Box::new(d.solver(setup)?)))
            .is_err()
    );
    assert!(s.device().is_none());
    // Más agua de la que entra en 32 bits.
    let mut s = Solver::new(&g, Params::default(), vec![], vec![IMPERVIOUS], None).unwrap();
    s.set_state(|_| [300.0, 0.0, 0.0]);
    let d = Device::open().unwrap();
    assert!(
        s.accelerate(|setup| Ok(Box::new(d.solver(setup)?)))
            .is_err()
    );
}

#[test]
fn measures_this_computer() {
    let _card = one_at_a_time();
    let Ok(d) = Device::open() else { return };
    let m = hs_gpu::measure(150).unwrap();
    println!("{m:?}, ventaja {:.2}", m.gain());
    assert!(m.agrees() && m.cpu > 0.0 && m.gpu > 0.0);
    // Un emulador nunca se recomienda, por rápido que parezca.
    assert!(!(d.is_software() && m.worthwhile()));
}

/// Los cuatro modelos de infiltración, con dos eventos separados por horas
/// secas, dan lo mismo que en la CPU (que se compara con SWMM en
/// `hs-hydrology`). Todo queda retenido: sólo intervienen lluvia y suelo.
#[test]
fn infiltration_agrees_with_the_cpu() {
    let _card = one_at_a_time();
    let day = 86_400.0;
    let horton =
        |f0: f64, fmin: f64, k: f64, days: f64, max: Option<f64>| InfiltrationModel::Horton {
            f0_m_s: f0 * MM_H,
            fmin_m_s: fmin * MM_H,
            decay_1_s: k / 3600.0,
            dry_time_s: days * day,
            max_total_m: max.map(|m| m * MM),
        };
    let green_ampt = |s: f64, ks: f64, d: f64| InfiltrationModel::GreenAmpt {
        suction_m: s * MM,
        ks_m_s: ks * MM_H,
        deficit: d,
    };
    let curve = |cn: f64| InfiltrationModel::CurveNumber {
        cn,
        dry_time_s: 7.0 * day,
    };
    let models = [
        InfiltrationModel::Impervious,
        InfiltrationModel::Constant {
            rate_m_s: 5.0 * MM_H,
        },
        horton(76.2, 6.35, 4.14, 7.0, None),
        horton(40.0, 1.0, 2.0, 0.2, None),
        horton(40.0, 1.0, 2.0, 3.0, Some(15.0)),
        green_ampt(110.0, 10.9, 0.2),
        green_ampt(316.0, 0.3, 0.2),
        green_ampt(200.0, 2.0, 0.3),
        curve(70.0),
        curve(90.0),
    ];
    let n = models.len();
    let mut g = Grid::rectangular(n, 2, 1.0, 0.02, |_, _| 0.0);
    for c in 0..g.len() {
        g.material[c] = (c % n) as u16;
        // La mitad recibe menos lluvia, y no siempre hay excedente.
        g.rain_factor[c] = if c < n { 1.0 } else { 0.4 };
    }
    let materials: Vec<_> = models
        .iter()
        .map(|m| SurfaceMaterial {
            infiltration: *m,
            depression_m: 10.0,
        })
        .collect();
    let mut times: Vec<f64> = (0..=9).map(|k| f64::from(k) * 300.0).collect();
    times.extend((0..=5).map(|k| 14_400.0 + f64::from(k) * 300.0));
    let rates = [
        10.0, 30.0, 60.0, 90.0, 45.0, 20.0, 10.0, 5.0, 2.0, 0.0, 20.0, 80.0, 50.0, 25.0, 5.0,
    ];
    let rain = Hyetograph::new(times, rates.iter().map(|r| r * MM_H).collect()).unwrap();
    for source_dt in [2.0, 30.0] {
        let p = Params {
            source_dt,
            dt_max: 60.0,
            ..Default::default()
        };
        let make = || Solver::new(&g, p, vec![], materials.clone(), Some(rain.clone())).unwrap();
        let (mut cpu, mut gpu) = (make(), make());
        if !accelerate(&mut gpu) {
            return;
        }
        for t in [1800.0, 2700.0, 14_400.0, 18_000.0] {
            cpu.run_until(t);
            gpu.run_until(t);
            assert!(gpu.ledger().relative_error(gpu.storage()).abs() < 1e-9);
            let fallen = rain.depth_between(0.0, t);
            for c in 0..g.len() {
                let fell = fallen * g.rain_factor[c];
                let (a, b) = (fell - cpu.depth(c), fell - gpu.depth(c));
                println!(
                    "Δt {source_dt} s, t = {t} s, {:?}: {:.4} y {:.4} mm",
                    models[c % n],
                    a / MM,
                    b / MM
                );
                // Lo mismo que se le pide a la CPU frente a SWMM.
                assert!((a - b).abs() < 1e-3 * a.max(MM));
            }
        }
        for term in [MassTerm::Precipitation, MassTerm::Infiltration] {
            let (a, b) = (cpu.ledger().total(term), gpu.ledger().total(term));
            assert!((a - b).abs() < 1e-3 * a, "{term:?}: {a} y {b}");
        }
    }
}
