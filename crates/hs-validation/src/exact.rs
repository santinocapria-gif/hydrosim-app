//! Soluciones exactas de las ecuaciones de aguas someras.
//!
//! Recopilación: Delestre et al. (2013), *SWASHES*, Int. J. Numer. Meth.
//! Fluids 72. Los límites son los medidos con margen: fijan el desempeño actual,
//! no lo adornan.

use crate::model::{mass_error, solver};
use crate::{Kind, Outcome, Table, num, sci};
use anyhow::Result;
use hs_mesh::{Grid, Side};
use hs_surface::{Boundary, G, Order, Params, Solver, TimeSeries};

fn second() -> Params {
    Params::default()
}

/// Error medio absoluto de tirante sobre la primera fila (m).
fn l1_depth(s: &Solver, g: &Grid, exact: impl Fn(f64) -> f64) -> f64 {
    (0..g.nx)
        .map(|c| (s.depth(c) - exact(g.center(c)[0])).abs())
        .sum::<f64>()
        / g.nx as f64
}

/// Orden de convergencia observado entre dos mallas, la segunda del doble.
fn order(coarse: f64, fine: f64) -> f64 {
    (coarse / fine).log2()
}

fn convergence(title: &str, unit: &str, scale: f64, cells: &[usize], e: &[f64]) -> Table {
    let mut t = Table::new(title, &["Celdas", &format!("Error ({unit})"), "Orden"]);
    for (k, n) in cells.iter().enumerate() {
        let p = k
            .checked_sub(1)
            .map_or("—".into(), |j| num(order(e[j], e[k]), 2));
        t.rows.push(vec![n.to_string(), num(e[k] * scale, 3), p]);
    }
    t
}

/// Lago en reposo con lecho irregular, isla, obstáculos y cotas altas.
pub fn lake_at_rest() -> Result<Outcome> {
    let mut o = Outcome::new(
        "reposo",
        "Lago en reposo",
        Kind::Exact,
        "Agua quieta sobre un lecho irregular con una isla y obstáculos, a 500 m de cota.
         No debe moverse.",
    );
    let mut worst = 0.0f64;
    for order in [Order::First, Order::Second] {
        let mut g = Grid::rectangular(40, 30, 2.0, 0.03, |x, y| {
            500.0 + (0.3 * x).sin() * (0.4 * y).cos() + if x > 60.0 { 1.4 } else { 0.0 }
        });
        for c in [405, 406, 445, 446] {
            g.active[c] = false;
        }
        let p = Params { order, ..second() };
        let mut s = solver(&g, p, vec![])?;
        s.set_state(|c| [(500.6 - g.z[c]).max(0.0), 0.0, 0.0]);
        s.run_until(200.0);
        worst = (0..g.len()).map(|c| s.speed(c)).fold(worst, f64::max);
        o.mass.push(mass_error(&s));
    }
    o.check(
        "Velocidad espuria máxima",
        format!("{} m/s", sci(worst)),
        "≤ 1e-10 m/s".into(),
        worst <= 1e-10,
    );
    Ok(o)
}

/// Rotura de presa sobre lecho seco (Ritter, 1892).
fn ritter_depth(x: f64, t: f64, h0: f64, x0: f64) -> f64 {
    let c0 = (G * h0).sqrt();
    let xi = (x - x0) / t;
    if xi <= -c0 {
        h0
    } else if xi < 2.0 * c0 {
        (2.0 * c0 - xi).powi(2) / (9.0 * G)
    } else {
        0.0
    }
}

fn dam_break(n: usize, hl: f64, hr: f64, t: f64) -> Result<(Solver, Grid)> {
    let g = Grid::rectangular(n, 1, 100.0 / n as f64, 0.0, |_, _| 0.0);
    let mut s = solver(&g, second(), vec![])?;
    s.set_state(|c| [if g.center(c)[0] < 50.0 { hl } else { hr }, 0.0, 0.0]);
    s.run_until(t);
    Ok((s, g))
}

const DAM_CELLS: [usize; 3] = [200, 400, 800];

pub fn ritter() -> Result<Outcome> {
    let mut o = Outcome::new(
        "ritter",
        "Rotura de presa sobre lecho seco (Ritter)",
        Kind::Exact,
        "1 m de agua se libera sobre un canal seco y sin fricción. Ejercita el frente que
         avanza en seco.",
    );
    let mut e = Vec::new();
    for n in DAM_CELLS {
        let (s, g) = dam_break(n, 1.0, 0.0, 6.0)?;
        e.push(l1_depth(&s, &g, |x| ritter_depth(x, 6.0, 1.0, 50.0)));
        o.mass.push(mass_error(&s));
    }
    o.at_most(
        "Error medio de tirante, 800 celdas",
        e[2] * 1e3,
        2.0,
        2,
        "mm",
    );
    let p = order(e[1], e[2]);
    o.check("Orden de convergencia", num(p, 2), "≥ 0,7".into(), p >= 0.7);
    o.tables.push(convergence(
        "Error medio de tirante",
        "mm",
        1e3,
        &DAM_CELLS,
        &e,
    ));
    Ok(o)
}

/// Rotura de presa sobre lecho mojado (Stoker, 1957), con salto.
pub fn stoker() -> Result<Outcome> {
    let mut o = Outcome::new(
        "stoker",
        "Rotura de presa sobre lecho mojado (Stoker)",
        Kind::Exact,
        "Como el anterior, sobre 10 cm de agua: se forma un salto que viaja aguas abajo.",
    );
    let (hl, hr) = (1.0f64, 0.1f64);
    let (cl, cr) = ((G * hl).sqrt(), (G * hr).sqrt());
    // Velocidad del salto por bisección de las relaciones de salto.
    let state = |s: f64| {
        let hm = 0.5 * hr * ((1.0 + 8.0 * s * s / (cr * cr)).sqrt() - 1.0);
        let um = s * (1.0 - hr / hm);
        (hm, um, um + 2.0 * (G * hm).sqrt() - 2.0 * cl)
    };
    let (mut a, mut b) = (cr * 1.0001, 10.0 * cl);
    for _ in 0..200 {
        let m = 0.5 * (a + b);
        if state(m).2 > 0.0 { b = m } else { a = m }
    }
    let (shock, (hm, um, _)) = (a, state(a));
    let t = 6.0;
    let exact = |x: f64| {
        let xi = (x - 50.0) / t;
        if xi <= -cl {
            hl
        } else if xi < um - (G * hm).sqrt() {
            (2.0 * cl - xi).powi(2) / (9.0 * G)
        } else if xi < shock {
            hm
        } else {
            hr
        }
    };
    let mut e = Vec::new();
    for n in DAM_CELLS {
        let (s, g) = dam_break(n, hl, hr, t)?;
        e.push(l1_depth(&s, &g, exact));
        o.mass.push(mass_error(&s));
    }
    o.at_most(
        "Error medio de tirante, 800 celdas",
        e[2] * 1e3,
        1.0,
        2,
        "mm",
    );
    let p = order(e[1], e[2]);
    o.check("Orden de convergencia", num(p, 2), "≥ 0,7".into(), p >= 0.7);
    o.tables.push(convergence(
        "Error medio de tirante",
        "mm",
        1e3,
        &DAM_CELLS,
        &e,
    ));
    Ok(o)
}

/// Lado del dominio del cuenco (m).
pub(crate) const BOWL: f64 = 4.0;

/// Una vuelta en el cuenco con la malla de `n` × `n` celdas que devuelva
/// `mesh`: error relativo de tirante y de balance.
pub(crate) fn bowl(n: usize, mesh: impl Fn(Grid) -> Grid) -> Result<(f64, f64)> {
    let (a, h0, eta, l) = (1.0f64, 0.1f64, 0.5f64, BOWL);
    let w = (2.0 * G * h0).sqrt() / a;
    let bed = |x: f64, y: f64| {
        let r2 = (x - l / 2.0).powi(2) + (y - l / 2.0).powi(2);
        -h0 * (1.0 - r2 / (a * a))
    };
    let depth = |x: f64, y: f64, t: f64| {
        let (px, py) = (x - l / 2.0, y - l / 2.0);
        let surf = eta * h0 / (a * a) * (2.0 * px * (w * t).cos() + 2.0 * py * (w * t).sin() - eta);
        (surf - bed(x, y)).max(0.0)
    };
    let period = 2.0 * std::f64::consts::PI / w;
    let g = mesh(Grid::rectangular(n, n, l / n as f64, 0.0, bed));
    let mut s = solver(&g, second(), vec![])?;
    s.set_state(|c| {
        let [x, y] = g.center(c);
        [depth(x, y, 0.0), 0.0, eta * w]
    });
    let v0 = s.storage();
    s.run_until(period);
    let diff: f64 = (0..g.len())
        .filter(|c| g.active[*c])
        .map(|c| {
            let [x, y] = g.center(c);
            (s.depth(c) - depth(x, y, period)).abs() * g.area(c)
        })
        .sum();
    Ok((diff / v0, mass_error(&s)))
}

/// Superficie plana que rota en un paraboloide (Thacker, 1981).
pub fn thacker() -> Result<Outcome> {
    let mut o = Outcome::new(
        "thacker",
        "Plano que rota en un cuenco (Thacker)",
        Kind::Exact,
        "El agua gira en un cuenco parabólico sin fricción, con la orilla en movimiento
         permanente. Se compara tras una vuelta completa.",
    );
    let cells = [50, 100, 200];
    let mut e = Vec::new();
    for n in cells {
        let (error, mass) = bowl(n, |g| g)?;
        e.push(error);
        o.mass.push(mass);
    }
    o.at_most("Error relativo, 200 × 200", e[2] * 100.0, 3.0, 2, "%");
    let p = order(e[1], e[2]);
    o.check("Orden de convergencia", num(p, 2), "≥ 0,7".into(), p >= 0.7);
    let mut t = convergence("Error relativo tras una vuelta", "%", 100.0, &cells, &e);
    t.header[0] = "Celdas por lado".into();
    o.tables.push(t);
    Ok(o)
}

/// Permanente con fricción de Manning: se fija el perfil h(x) y se integra el
/// lecho que lo hace solución exacta. Devuelve error de tirante y de caudal
/// (relativos) y de balance.
fn macdonald_run(
    n: usize,
    q: f64,
    manning: f64,
    h: impl Fn(f64) -> f64,
    supercritical: bool,
) -> Result<[f64; 3]> {
    let l = 1000.0;
    let slope = |x: f64| {
        let dh = (h(x + 1e-3) - h(x - 1e-3)) / 2e-3;
        (q * q / (G * h(x).powi(3)) - 1.0) * dh - (manning * q).powi(2) / h(x).powf(10.0 / 3.0)
    };
    // Lecho por Simpson, fino, desde aguas abajo.
    let m = 20_000;
    let d = l / m as f64;
    let mut z = vec![0.0; m + 1];
    for k in (0..m).rev() {
        let x = k as f64 * d;
        z[k] = z[k + 1] - d / 6.0 * (slope(x) + 4.0 * slope(x + d / 2.0) + slope(x + d));
    }
    let bed = |x: f64| {
        let p = (x / d).clamp(0.0, m as f64 - 1e-9);
        let k = p as usize;
        z[k] + (p - k as f64) * (z[k + 1] - z[k])
    };
    let mut g = Grid::rectangular(n, 1, l / n as f64, manning, |x, _| bed(x));
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 1);
    let out = if supercritical {
        Boundary::FreeFall
    } else {
        Boundary::Stage(TimeSeries::constant(h(l)))
    };
    let inflow = Boundary::Discharge(TimeSeries::constant(q * g.dx));
    let mut s = solver(&g, second(), vec![inflow, out])?;
    s.set_state(|c| [h(g.center(c)[0]), 0.0, 0.0]);
    s.run_until(6000.0);
    let mean = (0..n).map(|c| h(g.center(c)[0])).sum::<f64>() / n as f64;
    let eq = (n / 10..n)
        .map(|c| (s.velocity(c)[0] * s.depth(c) - q).abs() / q)
        .fold(0.0, f64::max);
    Ok([l1_depth(&s, &g, &h) / mean, eq, mass_error(&s)])
}

pub fn macdonald() -> Result<Outcome> {
    let mut o = Outcome::new(
        "macdonald",
        "Canal con fricción (MacDonald)",
        Kind::Exact,
        "Régimen permanente en 1 km de canal con fricción de Manning y tirante variable,
         en régimen subcrítico y supercrítico (MacDonald et al., 1997).",
    );
    let cells = [50, 100, 200];
    let hc = |q: f64| (q * q / G).powf(1.0 / 3.0);
    let sub = |x: f64| hc(2.0) * (1.0 + 0.5 * (-16.0 * (x / 1000.0 - 0.5f64).powi(2)).exp());
    let sup = |x: f64| hc(2.5) * (1.0 - 0.2 * (-36.0 * (x / 1000.0 - 0.5f64).powi(2)).exp());
    for (name, limit) in [("subcrítico", 0.03), ("supercrítico", 0.5)] {
        let mut e = Vec::new();
        let mut eq = 0.0;
        for n in cells {
            let r = if name == "subcrítico" {
                macdonald_run(n, 2.0, 0.033, sub, false)?
            } else {
                macdonald_run(n, 2.5, 0.04, sup, true)?
            };
            e.push(r[0]);
            eq = r[1];
            o.mass.push(r[2]);
        }
        let what = |s: &str| format!("{s}, {name}, 200 celdas");
        o.at_most(&what("Error de tirante"), e[2] * 100.0, limit, 3, "%");
        o.at_most(&what("Error de caudal"), eq * 100.0, 1.0, 2, "%");
        let title = format!("Error de tirante, régimen {name}");
        o.tables.push(convergence(&title, "%", 100.0, &cells, &e));
    }
    o.note(
        "En régimen supercrítico el error casi no baja al refinar: queda hacia el final del
         tramo, donde el perfil elegido es casi crítico y el tirante, muy sensible.",
    );
    Ok(o)
}

/// Raíz de una función monótona en `[a, b]`.
fn bisect(mut a: f64, mut b: f64, f: impl Fn(f64) -> f64) -> f64 {
    let up = f(b) > f(a);
    for _ in 0..200 {
        let m = 0.5 * (a + b);
        if (f(m) > 0.0) == up { b = m } else { a = m }
    }
    0.5 * (a + b)
}

/// Flujo permanente sobre una lomada (Goutal y Maurel, 1997).
pub fn bump() -> Result<Outcome> {
    let mut o = Outcome::new(
        "lomada",
        "Flujo sobre una lomada, con y sin resalto",
        Kind::Exact,
        "Canal de 25 m con una lomada de 20 cm. En el primer caso el agua pasa en régimen
         subcrítico; en el segundo se acelera sobre la lomada y vuelve a frenar en un resalto
         hidráulico.",
    );
    let bed = |x: f64| (0.2 - 0.05 * (x - 10.0) * (x - 10.0)).max(0.0);
    for (name, q, out) in [("subcrítico", 4.42f64, 2.0f64), ("con resalto", 0.18, 0.33)] {
        let hc = (q * q / G).powf(1.0 / 3.0);
        let head = |h: f64| h + q * q / (2.0 * G * h * h);
        let sub = |e: f64| bisect(hc, e.max(hc), |h| head(h) - e);
        let sup = |e: f64| bisect(1e-3, hc, |h| head(h) - e);
        let e_out = head(out);
        // Con resalto el control es la cresta, en régimen crítico.
        let e_crest = 0.2 + 1.5 * hc;
        let momentum = |h: f64| q * q / (G * h) + 0.5 * h * h;
        let jump = (name == "con resalto").then(|| {
            bisect(10.001, 11.999, |x| {
                momentum(sup(e_crest - bed(x))) - momentum(sub(e_out - bed(x)))
            })
        });
        let exact = |x: f64| match jump {
            None => sub(e_out - bed(x)),
            Some(_) if x < 10.0 => sub(e_crest - bed(x)),
            Some(j) if x < j => sup(e_crest - bed(x)),
            Some(_) => sub(e_out - bed(x)),
        };
        let cells = [60, 125, 250];
        let mut e = Vec::new();
        let mut last = [0.0; 2];
        for n in cells {
            let mut g = Grid::rectangular(n, 1, 25.0 / n as f64, 0.0, |x, _| bed(x));
            g.set_side(Side::West, 0);
            g.set_side(Side::East, 1);
            let b = vec![
                Boundary::Discharge(TimeSeries::constant(q * g.dx)),
                Boundary::Stage(TimeSeries::constant(out)),
            ];
            let mut s = solver(&g, second(), b)?;
            s.set_state(|c| [(out - g.z[c]).max(0.0), 0.0, 0.0]);
            s.run_until(if jump.is_some() { 1000.0 } else { 300.0 });
            let mean = (0..n).map(|c| exact(g.center(c)[0])).sum::<f64>() / n as f64;
            e.push(l1_depth(&s, &g, exact) / mean);
            o.mass.push(mass_error(&s));
            if let Some(j) = jump {
                // Resalto: mayor subida de nivel entre celdas aguas abajo de la cresta.
                let level = |c: usize| s.depth(c) + g.z[c];
                let c = (n * 2 / 5..n - 1)
                    .max_by(|a, b| {
                        let rise = |c: usize| level(c + 1) - level(c);
                        rise(*a).total_cmp(&rise(*b))
                    })
                    .unwrap_or(0);
                last = [(g.center(c)[0] + 0.5 * g.dx - j).abs(), g.dx];
            }
        }
        let what = format!("Error de tirante, {name}, 250 celdas");
        let limit = if jump.is_some() { 1.0 } else { 0.1 };
        o.at_most(&what, e[2] * 100.0, limit, 3, "%");
        if jump.is_some() {
            let [d, dx] = last;
            o.at_most("Posición del resalto", d * 100.0, 200.0 * dx, 1, "cm");
        }
        let title = format!("Error de tirante, {name}");
        o.tables.push(convergence(&title, "%", 100.0, &cells, &e));
    }
    Ok(o)
}

/// Agua que pasa por encima de un cordón o un muro de una celda de ancho.
///
/// Sin fricción, la energía aguas arriba es la de la corriente crítica sobre el
/// coronamiento, sea cual sea su ancho: `E = z + 1,5 hc`.
pub fn curb() -> Result<Outcome> {
    let mut o = Outcome::new(
        "cordon",
        "Agua que pasa sobre un cordón o un muro",
        Kind::Exact,
        "Un cordón de 15 cm y un muro de 1 m, de una sola celda de 1 m de ancho, como los que
         salen de las líneas de quiebre. En régimen permanente y sin fricción, la carga aguas
         arriba es la de la corriente crítica sobre el coronamiento.",
    );
    let (n, dx) = (100, 1.0);
    let wall = 60;
    let mut t = Table::new(
        "Carga sobre el coronamiento",
        &[
            "Altura (m)",
            "Caudal (m³/s por m)",
            "Exacta (cm)",
            "Calculada (cm)",
            "Error",
        ],
    );
    let mut worst = 0.0f64;
    let mut dry = 0.0f64;
    for top in [0.15, 1.0] {
        let grid = || {
            let mut g = Grid::rectangular(n, 1, dx, 0.0, |x, _| {
                if (x / dx) as usize == wall { top } else { 0.0 }
            });
            g.set_side(Side::West, 0);
            g.set_side(Side::East, 1);
            g
        };
        for head in [0.05, 0.2] {
            let g = grid();
            let q = (G * (head / 1.5f64).powi(3)).sqrt();
            let b = vec![
                Boundary::Discharge(TimeSeries::constant(q * dx)),
                Boundary::FreeFall,
            ];
            let mut s = solver(&g, second(), b)?;
            s.set_state(|c| [if c < wall { top } else { 0.0 }, 0.0, 0.0]);
            s.run_until(4000.0);
            let c = wall - 10;
            let h = s.depth(c);
            let e = h + (q / h).powi(2) / (2.0 * G) - top;
            let error = (e - head) / head;
            worst = worst.max(error.abs());
            o.mass.push(mass_error(&s));
            t.rows.push(vec![
                num(top, 2),
                num(q, 4),
                num(head * 100.0, 1),
                num(e * 100.0, 2),
                format!("{} %", num(error * 100.0, 1)),
            ]);
        }
        // Un centímetro por debajo no pasa nada.
        let g = grid();
        let closed = Boundary::Discharge(TimeSeries::constant(0.0));
        let mut s = solver(&g, second(), vec![closed, Boundary::FreeFall])?;
        s.set_state(|c| [if c < wall { top - 0.01 } else { 0.0 }, 0.0, 0.0]);
        s.run_until(600.0);
        dry = dry.max((wall..n).map(|c| s.depth(c)).sum::<f64>() * dx);
    }
    o.at_most(
        "Error de la carga sobre el coronamiento",
        worst * 100.0,
        10.0,
        1,
        "%",
    );
    o.at_most(
        "Agua que pasa con el nivel 1 cm por debajo",
        dry,
        0.0,
        3,
        "m³/m",
    );
    o.tables.push(t);
    o.note(
        "Es la solución de las ecuaciones promediadas en la vertical. Sobre un muro delgado de
         verdad la lámina se despega y pasa más agua con la misma carga: 6 % más si el muro es
         alto, y más si es bajo frente a la lámina (fórmula de Rehbock).",
    );
    Ok(o)
}

/// Tirante detrás de un resalto oblicuo y su ángulo con la corriente.
fn oblique(h1: f64, v: f64, theta: f64) -> (f64, f64) {
    let fr2 = v * v / (G * h1);
    let ratio = |b: f64| 0.5 * ((1.0 + 8.0 * fr2 * b.sin().powi(2)).sqrt() - 1.0);
    // La solución débil está entre el ángulo de Mach y la desviación máxima.
    let weak = |b: f64| (b - theta).tan() * ratio(b) - b.tan();
    let beta = bisect((1.0 / fr2.sqrt()).asin().max(theta + 1e-6), 1.0, weak);
    (h1 * ratio(beta), beta)
}

/// Corriente supercrítica desviada por una pared. `stairs`: la pared es oblicua
/// a la malla y queda escalonada; si no, la oblicua es la corriente.
/// Devuelve el tirante medio detrás del resalto, lejos de la pared.
fn deflected(dx: f64, stairs: bool, o: &mut Outcome) -> Result<f64> {
    let (h1, v, theta) = (1.0f64, 8.57f64, 8.95f64.to_radians());
    let beta = oblique(h1, v, theta).1;
    // Agua de sobra aguas arriba: los bordes no llegan a influir en 7 s.
    let (west, north, south, t) = (84.0, 40.0, if stairs { 0.0 } else { 20.0 }, 7.0);
    let nx = ((west + 26.0) / dx) as usize;
    let ny = ((north + south) / dx) as usize;
    let mut g = Grid::rectangular(nx, ny, dx, 0.0, |_, _| 0.0);
    g.origin = [-west, north];
    let wall = |x: f64| if stairs { x * theta.tan() } else { 0.0 };
    for c in 0..g.len() {
        let [x, y] = g.center(c);
        // Alineada: una placa de una celda, con agua también debajo.
        g.active[c] = x < 0.0 || y > wall(x) || (!stairs && y < -dx);
    }
    g.set_side(Side::East, 0);
    let mut s = solver(&g, second(), vec![Boundary::FreeFall])?;
    let dir = if stairs { 0.0 } else { -theta };
    s.set_state(|_| [h1, v * dir.cos(), v * dir.sin()]);
    s.run_until(t);
    o.mass.push(mass_error(&s));
    let shock = |x: f64| x * (beta + dir).tan();
    let (mut sum, mut n) = (0.0, 0);
    for c in 0..g.len() {
        let [x, y] = g.center(c);
        let (a, b) = (wall(x), shock(x));
        if (14.0..20.0).contains(&x) && y > a + 0.25 * (b - a) && y < a + 0.7 * (b - a) {
            sum += s.depth(c);
            n += 1;
        }
    }
    Ok(sum / n as f64)
}

pub fn oblique_jump() -> Result<Outcome> {
    let mut o = Outcome::new(
        "resalto-oblicuo",
        "Resalto oblicuo contra una pared",
        Kind::Exact,
        "Una corriente rápida (1 m, 8,57 m/s) se desvía 8,95° contra una pared y forma un
         resalto oblicuo. Con la pared alineada a la malla se mide el esquema; con la pared
         oblicua, el efecto de representarla con celdas en escalera.",
    );
    let exact = oblique(1.0, 8.57, 8.95f64.to_radians()).0;
    let mut t = Table::new(
        "Tirante detrás del resalto (exacto: 1,500 m)",
        &["Celda (m)", "Pared alineada (m)", "Pared escalonada (m)"],
    );
    debug_assert!((exact - 1.5).abs() < 2e-3);
    let mut last = [0.0; 2];
    for dx in [0.5, 0.25] {
        last = [deflected(dx, false, &mut o)?, deflected(dx, true, &mut o)?];
        t.rows
            .push(vec![num(dx, 2), num(last[0], 3), num(last[1], 3)]);
    }
    let error = |h: f64| (h / exact - 1.0).abs() * 100.0;
    o.at_most(
        "Error de tirante, pared alineada",
        error(last[0]),
        1.0,
        2,
        "%",
    );
    o.at_most(
        "Error de tirante, pared escalonada",
        error(last[1]),
        10.0,
        1,
        "%",
    );
    o.tables.push(t);
    Ok(o)
}

/// Lámina delgada uniforme sobre un plano, con desnivel entre celdas mayor que
/// el tirante: el régimen de lluvia sobre césped.
pub fn thin_film() -> Result<Outcome> {
    let mut o = Outcome::new(
        "lamina",
        "Lámina delgada en una ladera",
        Kind::Exact,
        "1 l/s por metro sobre césped al 2 %, con desnivel entre celdas mayor que el tirante.
         Debe dar el tirante normal de Manning.",
    );
    let (slope, manning, q) = (0.02, 0.15, 1.0e-3);
    let hn = (q * manning / f64::sqrt(slope)).powf(0.6);
    let mut g = Grid::rectangular(60, 1, 2.0, manning, |x, _| 10.0 - slope * x);
    g.set_side(Side::West, 0);
    g.set_side(Side::East, 1);
    let b = vec![
        Boundary::Discharge(TimeSeries::constant(q * g.dx)),
        Boundary::NormalDepth { slope },
    ];
    let mut s = solver(&g, second(), b)?;
    s.run_until(7200.0);
    let worst = (2..58)
        .map(|c| (s.depth(c) / hn - 1.0).abs())
        .fold(0.0, f64::max);
    o.at_most("Error máximo de tirante", worst * 100.0, 0.5, 3, "%");
    o.mass.push(mass_error(&s));
    Ok(o)
}
