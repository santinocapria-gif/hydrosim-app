// Un paso de aguas someras, igual al de `hs_surface::solver` (segundo orden)
// pero en f32.
//
// El tirante se lleva en unidades enteras de 2⁻²⁴ m y lo que pasa por cada
// cara también es entero: lo que sale de una celda es exactamente lo que entra
// en la otra, y el volumen no depende del redondeo. El terreno usa la misma
// unidad; los desniveles entre celdas vecinas son exactos aunque la cota no
// entre en un f32.

const G: f32 = 9.80665;
const UNIT: f32 = 1.0 / 16777216.0;
const WHOLE: u32 = 24u;
const PART: u32 = 0xffffffu;

struct Params {
    nx: u32,
    ny: u32,
    edges: u32,
    bounds: u32,
    dx: f32,
    h_dry: f32,
    courant: f32,
    dt_max: f32,
    source_dt: f32,
    watched: u32,
    ordered: u32,
    spare: u32,
}

/// Cota: metros enteros y fracción.
struct Bed {
    whole: i32,
    part: u32,
}

struct Rough {
    manning: f32,
    /// Material más uno; 0: celda inactiva.
    material: u32,
}

/// Lo que pasa por una cara además de la masa: empuje sobre la celda de atrás,
/// sobre la de adelante y arrastre tangencial. Los empujes incluyen el del
/// fondo (`with_bed`).
struct Push {
    back: f32,
    front: f32,
    drag: f32,
}

struct Pair {
    x: Push,
    y: Push,
}

struct Clock {
    start: f32,
    /// Duración de la ventana y cuánto de ella pasó.
    length: f32,
    elapsed: f32,
    dt: f32,
    dt_min: f32,
    middle: f32,
    /// Mayor lámina impuesta en un borde al empezar y al terminar la ventana.
    edge_first: f32,
    edge_last: f32,
    above: f32,
    steps: u32,
    /// 1: ventana terminada; 2: la solución dejó de valer.
    status: u32,
    clipped: atomic<u32>,
    drained: atomic<u32>,
    speed: atomic<u32>,
    froude: atomic<u32>,
    deepest: atomic<u32>,
    /// Pasado este tiempo de la ventana no empieza otro paso.
    pause: f32,
    /// Cada cuánto se aplican lluvia e infiltración (s); 0: no hay.
    every: f32,
    /// Lluvia de la ventana (m/s).
    rate: f32,
    /// Segundos y lluvia (m) sin aplicar de antes de la ventana.
    since: f32,
    carry: f32,
    /// Hasta qué momento de la ventana están aplicadas.
    soaked: f32,
    /// Duración (s) y lluvia (m) del tramo por aplicar.
    span: f32,
    rain: f32,
}

struct Edge {
    cell: u32,
    /// Bit 0: eje y. Bit 1: la celda está adelante (la normal apunta atrás).
    side: u32,
    bound: u32,
    node: u32,
}

struct Bound {
    kind: u32,
    first: u32,
    count: u32,
    curve: u32,
    curve_count: u32,
    /// Cota del nivel al empezar la ventana: metros y fracción.
    whole: i32,
    part: u32,
    /// Cuánto sube hasta el final (m).
    rise: f32,
    q0: f32,
    q1: f32,
    slope: f32,
    share: f32,
}

struct Peak {
    depth: f32,
    speed: f32,
    depth_speed: f32,
    /// Negativo si nunca llegó.
    arrival: f32,
    froude: f32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> beds: array<Bed>;
/// Tirante, caudales por unidad de ancho y lámina retenida.
@group(0) @binding(2) var<storage, read> state: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read_write> result: array<vec4<u32>>;
/// Caras oeste y norte de cada nudo de una grilla de (nx + 1) × (ny + 1).
@group(0) @binding(4) var<storage, read_write> pushes: array<Pair>;
@group(0) @binding(5) var<storage, read_write> supply: array<f32>;
/// Agua que pasa por cada cara, en pares de unidades.
@group(0) @binding(6) var<storage, read_write> moved: array<vec2<i32>>;
@group(0) @binding(7) var<storage, read_write> clock: Clock;
@group(0) @binding(8) var<storage, read_write> sizes: array<u32, 12>;
@group(0) @binding(9) var<storage, read> edges: array<Edge>;
@group(0) @binding(10) var<storage, read_write> bounds: array<Bound>;
@group(0) @binding(11) var<storage, read> curve: array<vec2<f32>>;
/// Entrada y salida por cara de borde, en 64 bits.
@group(0) @binding(12) var<storage, read_write> accounts: array<vec4<u32>>;
@group(0) @binding(13) var<storage, read_write> peaks: array<Peak>;
@group(0) @binding(14) var<storage, read_write> mail: array<u32>;
@group(0) @binding(15) var<storage, read> orders: array<vec2<u32>>;
@group(0) @binding(16) var<storage, read_write> ground: array<Ground>;
@group(0) @binding(17) var<storage, read> soils: array<Soil>;
/// Fracción de la lluvia que recibe cada celda.
@group(0) @binding(18) var<storage, read> catches: array<f32>;
@group(0) @binding(19) var<storage, read_write> told: array<vec2<u32>>;
@group(0) @binding(20) var<storage, read> rough: array<Rough>;
/// Masa por cada cara (m²/s), aparte: casi todas las pasadas usan sólo esto.
@group(0) @binding(21) var<storage, read_write> masses: array<vec2<f32>>;

fn meters(h: u32) -> f32 {
    return f32(h) * UNIT;
}

fn wet(c: u32) -> bool {
    return meters(state[c].x) >= p.h_dry;
}

fn open(c: u32) -> bool {
    return rough[c].material != 0u;
}

fn exact(whole: i32, part: i32) -> f32 {
    if abs(whole) < 100 {
        return f32((whole << WHOLE) + part) * UNIT;
    }
    return f32(whole) + f32(part) * UNIT;
}

/// Desnivel de la superficie del agua de `a` a `b`.
fn rise(a: u32, b: u32) -> f32 {
    let ha = state[a].x;
    let hb = state[b].x;
    let whole = beds[b].whole - beds[a].whole + i32(hb >> WHOLE) - i32(ha >> WHOLE);
    let part = i32(beds[b].part + (hb & PART)) - i32(beds[a].part + (ha & PART));
    return exact(whole, part);
}

/// Cuánto está el nivel de un borde por encima del terreno de una celda, en
/// el instante medio del paso.
fn above_bed(b: u32, c: u32) -> f32 {
    let whole = bounds[b].whole - beds[c].whole;
    let part = i32(bounds[b].part) - i32(beds[c].part);
    return exact(whole, part) + clock.middle * bounds[b].rise;
}

fn critical(h: f32) -> f32 {
    if h > 0.0 {
        return h * sqrt(G * h);
    }
    return 0.0;
}

/// Capacidad de conducción por unidad de ancho (Manning).
fn conveyance(c: u32) -> f32 {
    let h = meters(state[c].x);
    if h < p.h_dry {
        return 0.0;
    }
    return pow(h, 5.0 / 3.0) / max(rough[c].manning, 1e-3);
}

/// Tirante, velocidad normal y tangencial a las caras del eje.
fn load(c: u32, axis: u32) -> vec3<f32> {
    let s = state[c];
    let h = meters(s.x);
    if h < p.h_dry {
        return vec3(h, 0.0, 0.0);
    }
    let v = vec2(bitcast<f32>(s.y), bitcast<f32>(s.z)) / h;
    if axis == 0u {
        return vec3(h, v.x, v.y);
    }
    return vec3(h, v.y, v.x);
}

/// Valores de una celda en una de sus caras. `off` es la cota del agua en la
/// cara respecto de la del centro.
struct Side {
    h: f32,
    off: f32,
    u: f32,
    v: f32,
}

struct Sides {
    lo: Side,
    hi: Side,
}

fn minmod(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return select(vec4(0.0), sign(a) * min(abs(a), abs(b)), a * b > vec4(0.0));
}

/// Reconstrucción lineal limitada (ver `muscl` en `hs_surface::solver`).
fn sides(c: u32, axis: u32) -> Sides {
    let s = load(c, axis);
    let flat = Side(s.x, 0.0, s.y, s.z);
    if s.x < p.h_dry {
        return Sides(flat, flat);
    }
    var at = c % p.nx;
    var last = p.nx - 1u;
    var stride = 1u;
    if axis == 1u {
        at = c / p.nx;
        last = p.ny - 1u;
        stride = p.nx;
    }
    var before = false;
    var after = false;
    if at > 0u {
        before = open(c - stride);
    }
    if at < last {
        after = open(c + stride);
    }
    var a = vec4(0.0);
    var b = vec4(0.0);
    var other = 0.0;
    if before {
        let n = load(c - stride, axis);
        // Tirante, cota del agua, velocidades.
        a = vec4(s.x - n.x, rise(c - stride, c), s.y - n.y, s.z - n.z);
        other = n.x;
    }
    if after {
        let n = load(c + stride, axis);
        b = vec4(n.x - s.x, rise(c, c + stride), n.y - s.y, n.z - s.z);
        other = n.x;
    }
    var d = vec4(0.0);
    if before && after {
        d = minmod(a, b);
    } else {
        d = (a + b) * clamp((other - p.h_dry) / (0.5 * s.x), 0.0, 1.0);
    }
    let half_h = clamp(0.5 * d.x, -0.5 * s.x, 0.5 * s.x);
    let half_w = 0.5 * d.y;
    let h_lo = s.x - half_h;
    let h_hi = s.x + half_h;
    // Pesos que conservan la cantidad de movimiento media de la celda.
    let k_lo = 0.5 * h_hi / s.x;
    let k_hi = 0.5 * h_lo / s.x;
    // El fondo en la cara queda entre los de las dos celdas.
    var off_lo = -half_w;
    var off_hi = half_w;
    if before {
        off_lo = held(off_lo, h_lo, s.x, a.x - a.y - s.x);
    }
    if after {
        off_hi = held(off_hi, h_hi, s.x, b.y - b.x - s.x);
    }
    return Sides(
        Side(h_lo, off_lo, s.y - k_lo * d.z, s.z - k_lo * d.w),
        Side(h_hi, off_hi, s.y + k_hi * d.z, s.z + k_hi * d.w),
    );
}

/// Cota del agua en una cara con tirante `h`, corregida para que el fondo quede
/// entre el de la celda, `own` por debajo de su agua, y el de la vecina.
fn held(off: f32, h: f32, own: f32, other: f32) -> f32 {
    return clamp(off, min(-own, other) + h, max(-own, other) + h);
}

/// HLLC: masa, cantidad de movimiento normal y tangencial.
fn hllc(hl: f32, ul: f32, vl: f32, hr: f32, ur: f32, vr: f32) -> vec3<f32> {
    if hl <= 0.0 && hr <= 0.0 {
        return vec3(0.0);
    }
    let cl = sqrt(G * hl);
    let cr = sqrt(G * hr);
    var sl: f32;
    var sr: f32;
    if hl <= 0.0 {
        sl = ur - 2.0 * cr;
        sr = ur + cr;
    } else if hr <= 0.0 {
        sl = ul - cl;
        sr = ul + 2.0 * cl;
    } else {
        let cs = max(0.5 * (cl + cr) + 0.25 * (ul - ur), 0.0);
        let us = 0.5 * (ul + ur) + cl - cr;
        sl = min(ul - cl, us - cs);
        sr = max(ur + cr, us + cs);
    }
    let ml = hl * ul;
    let mr = hr * ur;
    let pl = ml * ul + 0.5 * G * hl * hl;
    let pr = mr * ur + 0.5 * G * hr * hr;
    var m = ml;
    var q = pl;
    if sl < 0.0 {
        if sr <= 0.0 {
            m = mr;
            q = pr;
        } else {
            let d = 1.0 / (sr - sl);
            m = (sr * ml - sl * mr + sl * sr * (hr - hl)) * d;
            q = (sr * pl - sl * pr + sl * sr * (mr - ml)) * d;
        }
    }
    return vec3(m, q, m * select(vr, vl, m > 0.0));
}

/// El empuje `push` de una cara más el del fondo dentro de la celda, con `own`
/// de tirante en el centro: la diferencia entre sus dos caras incluye la fuerza
/// de la pendiente. Descuenta la presión del centro, igual en las dos, para que
/// con agua quieta los empujes sean chicos y f32 no los redondee.
fn with_bed(push: f32, s: Side, own: u32) -> f32 {
    let h = meters(state[own].x);
    return (push - 0.5 * G * h * h) + G * h * (s.off - (s.h - h));
}

fn wall(s: Side) -> f32 {
    return hllc(s.h, s.u, s.v, s.h, -s.u, s.v).y;
}

/// Agua que va hacia un escalón que sube `rise` (ver `climb` en
/// `hs_surface::flux`).
fn climb(h: f32, u: f32, rise: f32) -> vec2<f32> {
    let e = h + u * u / (2.0 * G) - rise;
    if e <= 0.0 {
        return vec2(0.0);
    }
    let q = h * u;
    // En dos partes: el cubo de una energía de milímetros sale de rango.
    let part = q / (e * sqrt(G * e));
    let m = 3.375 * part * part;
    if m >= 1.0 {
        let d = 2.0 / 3.0 * e;
        return vec2(d, sqrt(G * d));
    }
    var y = 0.5 * m / (1.0 + sqrt(1.0 - m));
    for (var k = 0; k < 3; k++) {
        let a = 3.0 - 2.0 * y;
        y = min(y - (y * a * a - 2.0 * m) / (a * max(3.0 - 6.0 * y, 1e-3)), 0.5);
    }
    var d = e * (1.0 - 2.0 / 3.0 * y);
    if u * u > G * h {
        d = e / 3.0 * (y + sqrt(3.0 * y * (2.0 - y)));
    }
    if d > 0.0 {
        return vec2(d, q / d);
    }
    return vec2(0.0);
}

/// Desnivel, relativo al tirante, desde el que cuenta la energía.
const STEP: f32 = 1e-6;

/// Tirante y velocidad de `s` sobre el fondo común de la cara, y el empuje que
/// el escalón le hace. `under` es cuánto está ese fondo por encima del de `s`,
/// `up` cuánto sube el escalón y `u` la velocidad hacia él.
fn onto(s: Side, under: f32, depth: f32, up: f32, u: f32) -> vec3<f32> {
    if u > 0.0 && up > STEP * s.h {
        let d = climb(s.h, u, up);
        let q = d.x * d.y;
        return vec3(d, q * q / s.h - q * d.y + 0.5 * G * (s.h - d.x) * (s.h + d.x));
    }
    let h = max(min(depth, s.h), 0.0);
    return vec3(h, u, 0.5 * G * (s.h + h) * under);
}

/// Cara entre `a` y `b` (ver `interior` en `hs_surface::flux`). Las cotas se
/// miden desde el agua de `a`.
fn interior(l: Side, r: Side, step: f32) -> vec4<f32> {
    let wl = l.off;
    let wr = step + r.off;
    let zl = wl - l.h;
    let zr = wr - r.h;
    let zs = min(max(zl, zr), min(wl, wr));
    let a = onto(l, zs - zl, wl - zs, zr - zl, l.u);
    let b = onto(r, zs - zr, wr - zs, zl - zr, -r.u);
    let f = hllc(a.x, a.y, l.v, b.x, -b.y, r.v);
    return vec4(f.x, f.y + a.z, f.y + b.z, f.z);
}

fn face(l: bool, r: bool, a: u32, b: u32, axis: u32) -> vec4<f32> {
    if l && r {
        let wa = wet(a);
        let wb = wet(b);
        if !wa && !wb {
            return vec4(0.0);
        }
        let sa = sides(a, axis).hi;
        let sb = sides(b, axis).lo;
        var f = interior(sa, sb, rise(a, b));
        f.y = with_bed(f.y, sa, a);
        f.z = with_bed(f.z, sb, b);
        // El agua por debajo del umbral seco no se mueve.
        if !select(wb, wa, f.x > 0.0) {
            f.x = 0.0;
            f.w = 0.0;
        }
        return f;
    }
    if l {
        let s = sides(a, axis).hi;
        return vec4(0.0, with_bed(wall(s), s, a), 0.0, 0.0);
    }
    if r {
        var s = sides(b, axis).lo;
        s.u = -s.u;
        return vec4(0.0, 0.0, with_bed(wall(s), s, b), 0.0);
    }
    return vec4(0.0);
}

@compute @workgroup_size(64, 4)
fn face_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    let j = id.y;
    if i > p.nx || j > p.ny {
        return;
    }
    let c = j * p.nx + i;
    var here = false;
    if i < p.nx && j < p.ny {
        here = open(c);
    }
    var x = vec4(0.0);
    var y = vec4(0.0);
    if j < p.ny {
        var west = false;
        if i > 0u {
            west = open(c - 1u);
        }
        x = face(west, here, c - 1u, c, 0u);
    }
    if i < p.nx {
        var north = false;
        if j > 0u {
            north = open(c - p.nx);
        }
        y = face(north, here, c - p.nx, c, 1u);
    }
    let n = j * (p.nx + 1u) + i;
    masses[n] = vec2(x.x, y.x);
    pushes[n] = Pair(Push(x.y, x.z, x.w), Push(y.y, y.z, y.w));
}

const FREE_FALL: u32 = 0u;
const NORMAL_DEPTH: u32 = 1u;
const DISCHARGE: u32 = 2u;
const STAGE: u32 = 3u;
const RATING: u32 = 4u;

/// Lo que depende de todas las caras de un borde a la vez.
@compute @workgroup_size(1)
fn share_pass() {
    for (var b = 0u; b < p.bounds; b++) {
        let d = bounds[b];
        var share = 0.0;
        if d.kind == DISCHARGE {
            var sum = 0.0;
            for (var k = d.first; k < d.first + d.count; k++) {
                sum += critical(above_bed(b, edges[k].cell));
            }
            if sum > 0.0 {
                share = mix(d.q0, d.q1, clock.middle) / (sum * p.dx);
            }
        } else if d.kind == RATING {
            var sum = 0.0;
            var level = 0.0;
            for (var k = d.first; k < d.first + d.count; k++) {
                let c = edges[k].cell;
                let f = conveyance(c);
                let bed = f32(beds[c].whole) + meters(beds[c].part);
                sum += f;
                level += f * (bed + meters(state[c].x));
            }
            if sum > 0.0 {
                level /= sum;
                share = rated(d.curve, d.curve_count, level) / (sum * p.dx);
                let top = curve[d.curve + d.curve_count - 1u].x;
                clock.above = max(clock.above, level - top);
            }
        }
        bounds[b].share = share;
    }
}

fn rated(first: u32, count: u32, level: f32) -> f32 {
    if level < curve[first].x {
        return 0.0;
    }
    for (var k = first + 1u; k < first + count; k++) {
        let b = curve[k];
        if level < b.x {
            let a = curve[k - 1u];
            return mix(a.y, b.y, (level - a.x) / (b.x - a.x));
        }
    }
    return curve[first + count - 1u].y;
}

/// Masa saliente, empuje y arrastre en una cara de borde. `s.u` apunta afuera.
fn edge(s: Side, e: Edge) -> vec3<f32> {
    let c = e.cell;
    let dry = !wet(c);
    let kind = bounds[e.bound].kind;
    let closed = vec3(0.0, wall(s), 0.0);
    if kind == FREE_FALL && !dry {
        let f = hllc(s.h, s.u, s.v, 0.0, s.u, s.v);
        if f.x > 0.0 {
            return f;
        }
    } else if kind == NORMAL_DEPTH && !dry && s.h > 0.0 {
        let u = pow(s.h, 2.0 / 3.0) * sqrt(bounds[e.bound].slope) / rough[c].manning;
        let m = s.h * u;
        return vec3(m, m * u + 0.5 * G * s.h * s.h, m * s.v);
    } else if kind == RATING && !dry {
        let q = bounds[e.bound].share * conveyance(c);
        if q > 0.0 && s.h > 0.0 {
            return vec3(q, q * q / s.h + 0.5 * G * s.h * s.h, q * s.v);
        }
    } else if kind == DISCHARGE {
        let q = critical(above_bed(e.bound, c)) * bounds[e.bound].share;
        if q > 0.0 {
            let h = max(s.h, pow(q * q / G, 1.0 / 3.0));
            return vec3(-q, q * q / h + 0.5 * G * s.h * s.h, 0.0);
        }
    } else if kind == STAGE {
        // Fondo en la cara: el de la celda más lo que inclina la
        // reconstrucción.
        let bed = meters(state[c].x) + s.off - s.h;
        let h = max(above_bed(e.bound, c) - bed, 0.0);
        let w = sqrt(G * h);
        let u = max(s.u + 2.0 * (sqrt(G * s.h) - w), -w);
        let f = hllc(s.h, s.u, s.v, h, u, 0.0);
        if dry && f.x > 0.0 {
            return vec3(0.0, f.y, 0.0);
        }
        return f;
    }
    return closed;
}

@compute @workgroup_size(64)
fn edge_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    let k = id.x;
    if k >= p.edges {
        return;
    }
    let e = edges[k];
    let axis = e.side & 1u;
    let both = sides(e.cell, axis);
    var s = both.hi;
    var way = 1.0;
    if (e.side & 2u) != 0u {
        s = both.lo;
        way = -1.0;
    }
    s.u *= way;
    var f = edge(s, e);
    f.y = with_bed(f.y, s, e.cell);
    let out = Push(f.y, f.y, way * f.z);
    if axis == 0u {
        masses[e.node].x = way * f.x;
        pushes[e.node].x = out;
    } else {
        masses[e.node].y = way * f.x;
        pushes[e.node].y = out;
    }
}

/// Fracción de la salida que cada celda puede entregar. Deja margen para el
/// redondeo de las cuatro caras.
@compute @workgroup_size(64, 4)
fn limit_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.nx || id.y >= p.ny {
        return;
    }
    let c = id.y * p.nx + id.x;
    if !open(c) {
        // Lo que "sale" de acá es agua que entra por el borde.
        supply[c] = 1.0;
        return;
    }
    let n = id.y * (p.nx + 1u) + id.x;
    let out = clock.dt / p.dx * (max(masses[n + 1u].x, 0.0) - min(masses[n].x, 0.0)
        + max(masses[n + p.nx + 1u].y, 0.0) - min(masses[n].y, 0.0));
    let h = meters(state[c].x);
    let safe = max(h * (1.0 - 2e-6) - 8.0 * UNIT, 0.0);
    if out > safe {
        supply[c] = safe / out;
        if out > h {
            atomicAdd(&clock.drained, 1u);
        }
    } else {
        supply[c] = 1.0;
    }
}

fn given(mass: f32, back: bool, front: bool, a: u32, b: u32) -> f32 {
    if mass > 0.0 {
        if back {
            return supply[a];
        }
    } else if front {
        return supply[b];
    }
    return 1.0;
}

/// Fracción que entrega el donante de las caras oeste y norte de un nudo.
fn shares(i: u32, j: u32) -> vec2<f32> {
    let c = j * p.nx + i;
    let f = j * (p.nx + 1u) + i;
    var out = vec2(1.0);
    if j < p.ny {
        out.x = given(masses[f].x, i > 0u, i < p.nx, c - 1u, c);
    }
    if i < p.nx {
        out.y = given(masses[f].y, j > 0u, j < p.ny, c - p.nx, c);
    }
    return out;
}

fn units(mass: f32, share: f32) -> i32 {
    let v = mass * share * clock.dt / p.dx * (0.5 / UNIT);
    // Con la salida limitada, redondear al más cercano podría pasarse.
    return i32(select(round(v), trunc(v), share < 1.0));
}

fn moved_at(id: vec3<u32>) -> vec2<i32> {
    let f = masses[id.y * (p.nx + 1u) + id.x];
    let s = shares(id.x, id.y);
    return vec2(units(f.x, s.x), units(f.y, s.y));
}

@compute @workgroup_size(64, 4)
fn move_first(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x <= p.nx && id.y <= p.ny {
        moved[id.y * (p.nx + 1u) + id.x] = moved_at(id);
    }
}

@compute @workgroup_size(64, 4)
fn move_second(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x <= p.nx && id.y <= p.ny {
        moved[id.y * (p.nx + 1u) + id.x] += moved_at(id);
    }
}

/// Caudal al final de la etapa, con `h` ya calculado.
fn discharge(id: vec3<u32>, c: u32, n: u32, h: f32) -> vec2<f32> {
    if h < p.h_dry {
        return vec2(0.0);
    }
    let w = pushes[n];
    let e = pushes[n + 1u].x;
    let s = pushes[n + p.nx + 1u].y;
    let here = shares(id.x, id.y);
    let east = shares(id.x + 1u, id.y).x;
    let south = shares(id.x, id.y + 1u).y;
    let k = clock.dt / p.dx;
    let old = vec2(bitcast<f32>(state[c].y), bitcast<f32>(state[c].z));
    let q = old - k * vec2(
        (e.back - w.x.front) + (s.drag * south - w.y.drag * here.y),
        (s.back - w.y.front) + (e.drag * east - w.x.drag * here.x),
    );
    let manning = rough[c].manning;
    let size = length(q);
    if manning <= 0.0 || size == 0.0 {
        return q;
    }
    let drag = clock.dt * G * manning * manning / pow(h, 7.0 / 3.0);
    return q * 2.0 / (1.0 + sqrt(1.0 + 4.0 * drag * size));
}

fn leaving(n: u32) -> i32 {
    return moved[n + 1u].x - moved[n].x + moved[n + p.nx + 1u].y - moved[n].y;
}

/// `h − out`, sin pasar de cero.
fn take(h: u32, out: i32) -> u32 {
    if out > 0 && u32(out) > h {
        atomicAdd(&clock.clipped, u32(out) - h);
        return 0u;
    }
    return h - bitcast<u32>(out);
}

@compute @workgroup_size(64, 4)
fn update_first(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.nx || id.y >= p.ny {
        return;
    }
    let c = id.y * p.nx + id.x;
    if !open(c) {
        return;
    }
    let n = id.y * (p.nx + 1u) + id.x;
    let h = take(state[c].x, 2 * leaving(n));
    let q = discharge(id, c, n, meters(h));
    result[c] = vec4(h, bitcast<u32>(q.x), bitcast<u32>(q.y), state[c].w);
}

/// Media entre el estado inicial y dos etapas de Euler (Heun).
@compute @workgroup_size(64, 4)
fn update_second(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.nx || id.y >= p.ny {
        return;
    }
    let c = id.y * p.nx + id.x;
    if !open(c) {
        return;
    }
    let n = id.y * (p.nx + 1u) + id.x;
    let old = result[c];
    let out = leaving(n);
    let h = take(old.x, out);
    // El tirante de la segunda etapa.
    let full = take(h, out);
    var q = discharge(id, c, n, meters(full));
    q = 0.5 * (q + vec2(bitcast<f32>(old.y), bitcast<f32>(old.z)));
    if meters(h) < p.h_dry {
        q = vec2(0.0);
    }
    result[c] = vec4(h, bitcast<u32>(q.x), bitcast<u32>(q.y), old.w);
}

@compute @workgroup_size(64)
fn account_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    let k = id.x;
    if k >= p.edges {
        return;
    }
    let e = edges[k];
    var m = moved[e.node].x;
    if (e.side & 1u) != 0u {
        m = moved[e.node].y;
    }
    if (e.side & 2u) != 0u {
        m = -m;
    }
    var a = accounts[k];
    // En pares por etapa, pero cada etapa pesa la mitad.
    let v = u32(abs(m));
    if m < 0 {
        a.x += v;
        a.y += select(0u, 1u, a.x < v);
    } else {
        a.z += v;
        a.w += select(0u, 1u, a.z < v);
    }
    accounts[k] = a;
}

var<workgroup> fastest: atomic<u32>;
var<workgroup> wildest: atomic<u32>;
var<workgroup> highest: atomic<u32>;

/// Máximos por celda y lo que limita el paso.
@compute @workgroup_size(64, 4)
fn track_pass(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    if id.x < p.nx && id.y < p.ny {
        let c = id.y * p.nx + id.x;
        let s = state[c];
        let h = meters(s.x);
        var top = peaks[c];
        let depth = h + meters(s.w);
        top.depth = max(top.depth, depth);
        // `ARRIVAL_DEPTH`.
        if depth >= 0.05 && top.arrival < 0.0 {
            top.arrival = clock.start + clock.elapsed;
        }
        if h >= p.h_dry {
            let q = vec2(bitcast<f32>(s.y), bitcast<f32>(s.z));
            let v = q / h;
            let speed = length(v);
            let wave = sqrt(G * h);
            top.speed = max(top.speed, speed);
            top.depth_speed = max(top.depth_speed, h * speed);
            // Tirante mínimo para el número de Froude: `FROUDE_DEPTH`.
            if h >= 0.01 {
                top.froude = max(top.froude, speed / wave);
            }
            // Los positivos ordenan igual como enteros; un valor no finito
            // queda por encima de todos.
            atomicMax(&fastest, bitcast<u32>(max(abs(v.x), abs(v.y)) + wave) & 0x7fffffffu);
            atomicMax(&wildest, bitcast<u32>(speed / wave));
            atomicMax(&highest, s.x);
        }
        peaks[c] = top;
    }
    workgroupBarrier();
    if local == 0u {
        atomicMax(&clock.speed, atomicLoad(&fastest));
        atomicMax(&clock.froude, atomicLoad(&wildest));
        atomicMax(&clock.deepest, atomicLoad(&highest));
    }
}

/// Elige el paso. Sin tiempo por delante, anula las pasadas que siguen.
@compute @workgroup_size(1)
fn clock_pass() {
    let bits = atomicExchange(&clock.speed, 0u);
    let left = clock.length - clock.elapsed;
    if bits >= 0x7f800000u || atomicLoad(&clock.deepest) >= 0xf0000000u {
        clock.status = 2u;
    } else if clock.elapsed > 0.0 && (left <= 0.0 || clock.elapsed >= clock.pause) {
        clock.status = 1u;
    }
    if clock.status != 0u {
        for (var k = 0u; k < 12u; k++) {
            sizes[k] = 0u;
        }
        return;
    }
    // Lo que está por entrar por los bordes también limita el paso.
    let slope = (clock.edge_last - clock.edge_first) / clock.length;
    let ahead = select(0.0, min(p.dt_max, left), slope > 0.0);
    let deep = clock.edge_first + slope * (clock.elapsed + ahead);
    let s = max(bitcast<f32>(bits), 2.0 * sqrt(G * max(deep, 0.0)));
    var dt = min(p.dt_max, p.source_dt);
    if s > 0.0 {
        dt = min(p.courant * p.dx / s, p.dt_max);
    }
    // Sin dejar un resto ínfimo para el paso siguiente.
    if dt >= left {
        dt = left;
    } else if dt > 0.5 * left {
        dt = 0.5 * left;
    }
    clock.middle = (clock.elapsed + 0.5 * dt) / clock.length;
    clock.elapsed = select(clock.elapsed + dt, clock.length, dt == left);
    clock.dt = dt;
    clock.dt_min = min(clock.dt_min, dt);
    clock.steps += 1u;
}

fn swap_depth(c: u32, h: u32) {
    let old = result[c];
    var q = vec2(bitcast<f32>(old.y), bitcast<f32>(old.z));
    // El agua que se va se lleva su cantidad de movimiento.
    if meters(h) < p.h_dry {
        q = vec2(0.0);
    } else if h < old.x {
        q *= f32(h) / f32(old.x);
    }
    result[c].x = h;
    result[c].y = bitcast<u32>(q.x);
    result[c].z = bitcast<u32>(q.y);
}

/// Tirantes de algunas celdas, cambiados por la red de drenaje.
@compute @workgroup_size(64)
fn order_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < p.ordered {
        swap_depth(orders[id.x].x, orders[id.x].y);
    }
}

@compute @workgroup_size(64)
fn watch_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < p.watched {
        mail[id.x] = state[orders[id.x].x].x;
    }
}

// Lluvia, infiltración y retención en depresiones: las cuentas de
// `hs_hydrology::infiltration`, ordenadas para f32. Donde allá se restan dos
// acumulados casi iguales, acá se calcula directamente el incremento; y los
// acumulados se llevan en unidades enteras más un resto, porque sumar a un f32
// miles de incrementos chicos da un error que no se compensa.

const FT: f32 = 0.3048;
const ZERO_RATE: f32 = 1e-10 * FT;
const MIN_DEPTH: f32 = 0.004167 * FT;

const IMPERVIOUS: u32 = 0u;
const CONSTANT: u32 = 1u;
const HORTON: u32 = 2u;
const GREEN_AMPT: u32 = 3u;
const CURVE_NUMBER: u32 = 4u;

struct Soil {
    kind: u32,
    /// Lámina que retienen las depresiones, en unidades.
    depression: u32,
    /// Según el modelo; ver `Soil` en `lib.rs`.
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

/// Cantidad en unidades enteras más un resto de menos de una.
struct Tally {
    whole: u32,
    rest: f32,
}

struct Ground {
    /// Unidades llovidas e infiltradas desde la carga, y sus restos.
    fell: u32,
    lost: u32,
    fell_rest: f32,
    lost_rest: f32,
    /// Horton: tiempo equivalente (en 2⁻²⁴ de día) e infiltrado.
    /// Green-Ampt: infiltrado y contenido de la zona superior.
    /// Número de curva: lluvia del evento y capacidad.
    one: Tally,
    two: Tally,
    /// Green-Ampt: déficit, tiempo hasta otro evento, saturado (0 o 1).
    /// Número de curva: última tasa, capacidad del evento, infiltrado y tiempo
    /// sin lluvia.
    p: f32,
    q: f32,
    r: f32,
    s: f32,
}

fn tally(t: Tally, units: f32) -> Tally {
    let sum = t.rest + units;
    let n = floor(sum);
    return Tally(t.whole + bitcast<u32>(i32(n)), sum - n);
}

fn amount(t: Tally) -> f32 {
    return (f32(t.whole) + t.rest) * UNIT;
}

fn tallied(v: f32) -> Tally {
    return tally(Tally(0u, 0.0), v / UNIT);
}

/// `x − ln(1 + x)`, exacta también con `x` chico.
fn excess(x: f32) -> f32 {
    if x > 1.0 {
        return x - log(1.0 + x);
    }
    let s = x / (2.0 + x);
    let t = s * s;
    return x * s - 2.0 * s * t * (1.0 / 3.0 + t * (0.2 + t * (1.0 / 7.0
        + t * (1.0 / 9.0 + t * (1.0 / 11.0 + t * (1.0 / 13.0 + t / 15.0))))));
}

/// `1 − e^(−x)`.
fn decay(x: f32) -> f32 {
    if x > 0.2 {
        return 1.0 - exp(-x);
    }
    return x * (1.0 - x / 2.0 * (1.0 - x / 3.0 * (1.0 - x / 4.0 * (1.0 - x / 5.0))));
}

/// Lo que infiltra un suelo saturado en `ts` segundos, con `f1` acumulado (ver
/// `green_ampt_volume`).
fn green_ampt_gain(f1: f32, c1: f32, ks: f32, ts: f32) -> f32 {
    let least = ks * ts;
    if c1 <= 0.0 {
        return least;
    }
    if ts < 10.0 && f1 > 0.01 * c1 {
        return max(ks * (1.0 + c1 / f1) * ts, least);
    }
    let k = f1 + c1;
    var e = 0.0;
    for (var n = 0; n < 20; n++) {
        if e + f1 <= 0.0 {
            return least;
        }
        let g = e * f1 / k + c1 * excess(e / k) - least;
        let d = g * (e + k) / (e + f1);
        if abs(d) < 1e-5 * FT {
            return max(e, least);
        }
        e -= d;
    }
    return least;
}

/// Las cuatro devuelven la lámina infiltrada en `dt` (m).
fn green_ampt(g: ptr<function, Ground>, m: Soil, dt: f32, ia: f32, depth: f32) -> f32 {
    let suction = m.a;
    let ks = m.b;
    let deficit = m.c;
    // Zona superior en pies, su lámina máxima y el tiempo entre eventos.
    let lu_ft = m.d;
    let lu = lu_ft * FT;
    let most = deficit * lu;
    (*g).q -= dt;
    var df = 0.0;
    if (*g).r == 0.0 {
        if ia < ZERO_RATE {
            if amount((*g).two) <= 0.0 {
                return 0.0;
            }
            let dry = lu_ft / 90000.0 * most * dt;
            if dry >= amount((*g).two) {
                (*g).two = Tally(0u, 0.0);
                (*g).one = Tally(0u, 0.0);
                (*g).p = deficit;
                return 0.0;
            }
            (*g).two = tally((*g).two, -dry / UNIT);
            if (*g).q <= 0.0 {
                (*g).p = (most - amount((*g).two)) / lu;
                (*g).one = Tally(0u, 0.0);
            } else if dry >= amount((*g).one) {
                (*g).one = Tally(0u, 0.0);
            } else {
                (*g).one = tally((*g).one, -dry / UNIT);
            }
            return 0.0;
        }
        if ia <= ks {
            green_ampt_add(g, ia * dt, most);
            if (*g).q <= 0.0 {
                (*g).p = (most - amount((*g).two)) / lu;
                (*g).one = Tally(0u, 0.0);
            }
            return ia * dt;
        }
        (*g).q = 5400.0 / lu_ft;
        let c1 = (suction + depth) * (*g).p;
        // Volumen que satura la superficie.
        let fs = ks * c1 / (ia - ks);
        let f = amount((*g).one);
        if f <= fs {
            if f + ia * dt < fs {
                green_ampt_add(g, ia * dt, most);
                return ia * dt;
            }
            // Se satura dentro del paso.
            let ts = max(dt - (fs - f) / ia, 0.0);
            df = (fs - f) + min(green_ampt_gain(fs, c1, ks, ts), ia * ts);
            green_ampt_add(g, df, most);
            (*g).r = 1.0;
            return df;
        }
        (*g).r = 1.0;
    }
    if ia < ZERO_RATE {
        return 0.0;
    }
    (*g).q = 5400.0 / lu_ft;
    df = green_ampt_gain(amount((*g).one), (suction + depth) * (*g).p, ks, dt);
    if df > ia * dt {
        df = ia * dt;
        (*g).r = 0.0;
    }
    green_ampt_add(g, df, most);
    return df;
}

fn green_ampt_add(g: ptr<function, Ground>, df: f32, most: f32) {
    (*g).one = tally((*g).one, df / UNIT);
    (*g).two = tally((*g).two, df / UNIT);
    if amount((*g).two) > most {
        (*g).two = tallied(most);
    }
}

/// Segundos por unidad del tiempo equivalente de Horton.
const TICK: f32 = 86400.0 / 16777216.0;

fn horton(g: ptr<function, Ground>, m: Soil, dt: f32, fa: f32) -> f32 {
    let f0 = m.a;
    let fmin = m.b;
    let kd = m.c;
    let recovery = m.d;
    let most = m.e;
    let df = f0 - fmin;
    if df == 0.0 || kd == 0.0 {
        return f0 * dt;
    }
    let tp = (f32((*g).one.whole) + (*g).one.rest) * TICK;
    let e = exp(-kd * tp);
    if fa <= ZERO_RATE {
        // Recuperación de capacidad.
        let r = decay(recovery * dt);
        var left = 0.0;
        if e < 1e-20 {
            left = -log(max(r, 2.3e-16)) / kd;
            (*g).one = tally(Tally(0u, 0.0), left / TICK);
        } else {
            let y = r * (1.0 - e) / e;
            let back = (y - excess(y)) / kd;
            left = tp - back;
            if left <= 0.0 {
                left = 0.0;
                (*g).one = Tally(0u, 0.0);
            } else {
                (*g).one = tally((*g).one, -back / TICK);
            }
        }
        if most >= 0.0 {
            (*g).two = tallied(fmin * left + df / kd * decay(kd * left));
        }
        return 0.0;
    }
    let peak = df / kd * e;
    var gain = max(fmin * dt + peak * decay(kd * dt), fmin * dt);
    let limited = gain >= fa * dt;
    gain = min(gain, fa * dt);
    if tp + dt > 16.0 / kd || !limited {
        (*g).one = tally((*g).one, dt / TICK);
    } else {
        // Limitada por el agua disponible: tiempo equivalente por Newton.
        var t = 0.5 * dt;
        for (var n = 0; n < 8; n++) {
            let r = (fmin * t + peak * decay(kd * t) - gain) / (fmin + df * e * exp(-kd * t));
            t -= r;
            if abs(r) <= 1e-6 * dt {
                break;
            }
        }
        (*g).one = tally((*g).one, max(t, 0.0) / TICK);
    }
    if most >= 0.0 {
        gain = clamp(most - amount((*g).two), 0.0, gain);
        (*g).two = tally((*g).two, gain / UNIT);
    }
    return gain;
}

fn curve_number(g: ptr<function, Ground>, m: Soil, dt: f32, rain: f32, depth: f32) -> f32 {
    // Capacidad máxima y tiempo de secado.
    let top = m.a;
    let dry = m.b;
    let room = amount((*g).two);
    // Infiltrado del evento al terminar.
    var soaked = (*g).r;
    var gain = 0.0;
    if rain > ZERO_RATE {
        if (*g).s >= 0.06 * dry {
            (*g).one = Tally(0u, 0.0);
            (*g).r = 0.0;
            (*g).q = room;
        }
        (*g).s = 0.0;
        let first = amount((*g).one);
        (*g).one = tally((*g).one, rain * dt / UNIT);
        let last = amount((*g).one);
        let s = (*g).q;
        soaked = last * s / (last + s);
        if room > 0.0 {
            // Lo que faltaba infiltrar al empezar, casi siempre cero, más lo
            // que agrega el tramo.
            let behind = first * s / (first + s) - (*g).r;
            gain = max(behind + s / (first + s) * (s / (last + s)) * rain * dt, 0.0);
        }
    } else if depth > MIN_DEPTH && room > 0.0 {
        gain = min((*g).p * dt, room);
    } else {
        (*g).s += dt;
    }
    if gain > 0.0 {
        if gain > rain * dt + depth || rain <= ZERO_RATE {
            gain = min(gain, rain * dt + depth);
            soaked = (*g).r + gain;
        }
        (*g).r = soaked;
        if gain < room {
            (*g).two = tally((*g).two, -gain / UNIT);
        } else {
            (*g).two = Tally(0u, 0.0);
        }
    } else {
        (*g).two = tally((*g).two, top * dt / dry / UNIT);
        if amount((*g).two) > top {
            (*g).two = tallied(top);
        }
    }
    (*g).p = gain / dt;
    return gain;
}

/// Decide si al terminar el paso toca aplicar lluvia e infiltración.
@compute @workgroup_size(1)
fn due_pass() {
    let passed = clock.since + (clock.elapsed - clock.soaked);
    // El margen es el redondeo del tiempo en f32.
    if clock.status != 0u || passed < clock.every * (1.0 - 1e-5) {
        sizes[9] = 0u;
        return;
    }
    clock.span = passed;
    clock.rain = clock.carry + clock.rate * (clock.elapsed - clock.soaked);
    clock.since = 0.0;
    clock.carry = 0.0;
    clock.soaked = clock.elapsed;
    sizes[9] = sizes[0];
    sizes[10] = sizes[1];
    sizes[11] = 1u;
}

/// Lluvia e infiltración de un tramo de `span` segundos.
@compute @workgroup_size(64, 4)
fn source_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.nx || id.y >= p.ny {
        return;
    }
    let c = id.y * p.nx + id.x;
    if !open(c) {
        return;
    }
    let old = result[c];
    let m = soils[rough[c].material - 1u];
    var g = ground[c];
    let dt = clock.span;
    let fall = clock.rain * catches[c];
    let before = meters(old.x + old.w);
    let avail = fall + before;
    var soaked = 0.0;
    switch m.kind {
        case CONSTANT: {
            soaked = m.a * dt;
        }
        case HORTON: {
            soaked = horton(&g, m, dt, avail / dt);
        }
        case GREEN_AMPT: {
            soaked = green_ampt(&g, m, dt, avail / dt, before);
        }
        case CURVE_NUMBER: {
            soaked = curve_number(&g, m, dt, fall / dt, before);
        }
        default: {
        }
    }
    let fell = tally(Tally(0u, g.fell_rest), fall / UNIT);
    let wanted = tally(Tally(0u, g.lost_rest), clamp(soaked, 0.0, avail) / UNIT);
    var total = old.x + old.w + fell.whole;
    let lost = min(wanted.whole, total);
    g.fell += fell.whole;
    g.fell_rest = fell.rest;
    g.lost += lost;
    // Los dos restos no van a la par: puede faltar una unidad, que queda para
    // el tramo siguiente.
    g.lost_rest = min(f32(wanted.whole - lost) + wanted.rest, 2.0);
    ground[c] = g;
    // Primero se llena la depresión; el resto escurre.
    total -= lost;
    let retained = min(total, m.depression);
    swap_depth(c, total - retained);
    result[c].w = retained;
}

/// Unidades llovidas e infiltradas, para leerlas desde la CPU.
@compute @workgroup_size(64, 4)
fn tell_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < p.nx && id.y < p.ny {
        let c = id.y * p.nx + id.x;
        told[c] = vec2(ground[c].fell, ground[c].lost);
    }
}
