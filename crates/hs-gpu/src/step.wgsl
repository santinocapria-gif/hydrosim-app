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

/// Flujo por cara: masa, empuje sobre la celda de atrás, sobre la de adelante
/// y arrastre tangencial.
struct Pair {
    x: vec4<f32>,
    y: vec4<f32>,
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
/// Cota (metros enteros, fracción), Manning, activa.
@group(0) @binding(1) var<storage, read> cells: array<vec4<u32>>;
/// Tirante, caudales por unidad de ancho y lámina retenida.
@group(0) @binding(2) var<storage, read> state: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read_write> result: array<vec4<u32>>;
/// Caras oeste y norte de cada nudo de una grilla de (nx + 1) × (ny + 1).
@group(0) @binding(4) var<storage, read_write> faces: array<Pair>;
@group(0) @binding(5) var<storage, read_write> supply: array<f32>;
/// Agua que pasa por cada cara, en pares de unidades.
@group(0) @binding(6) var<storage, read_write> moved: array<vec2<i32>>;
@group(0) @binding(7) var<storage, read_write> clock: Clock;
@group(0) @binding(8) var<storage, read_write> sizes: array<u32, 9>;
@group(0) @binding(9) var<storage, read> edges: array<Edge>;
@group(0) @binding(10) var<storage, read_write> bounds: array<Bound>;
@group(0) @binding(11) var<storage, read> curve: array<vec2<f32>>;
/// Entrada y salida por cara de borde, en 64 bits.
@group(0) @binding(12) var<storage, read_write> accounts: array<vec4<u32>>;
@group(0) @binding(13) var<storage, read_write> peaks: array<Peak>;
@group(0) @binding(14) var<storage, read_write> mail: array<u32>;
@group(0) @binding(15) var<storage, read> orders: array<vec2<u32>>;

fn meters(h: u32) -> f32 {
    return f32(h) * UNIT;
}

fn wet(c: u32) -> bool {
    return meters(state[c].x) >= p.h_dry;
}

fn open(c: u32) -> bool {
    return cells[c].w != 0u;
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
    let whole = bitcast<i32>(cells[b].x) - bitcast<i32>(cells[a].x) + i32(hb >> WHOLE) - i32(ha >> WHOLE);
    let part = i32(cells[b].y + (hb & PART)) - i32(cells[a].y + (ha & PART));
    return exact(whole, part);
}

/// Cuánto está el nivel de un borde por encima del terreno de una celda, en
/// el instante medio del paso.
fn above_bed(b: u32, c: u32) -> f32 {
    let whole = bounds[b].whole - bitcast<i32>(cells[c].x);
    let part = i32(bounds[b].part) - i32(cells[c].y);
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
    return pow(h, 5.0 / 3.0) / max(bitcast<f32>(cells[c].z), 1e-3);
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
        var f = interior(sides(a, axis).hi, sides(b, axis).lo, rise(a, b));
        // El agua por debajo del umbral seco no se mueve.
        if !select(wb, wa, f.x > 0.0) {
            f.x = 0.0;
            f.w = 0.0;
        }
        return f;
    }
    if l {
        return vec4(0.0, wall(sides(a, axis).hi), 0.0, 0.0);
    }
    if r {
        var s = sides(b, axis).lo;
        s.u = -s.u;
        return vec4(0.0, 0.0, wall(s), 0.0);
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
    var out = Pair(vec4(0.0), vec4(0.0));
    if j < p.ny {
        var west = false;
        if i > 0u {
            west = open(c - 1u);
        }
        out.x = face(west, here, c - 1u, c, 0u);
    }
    if i < p.nx {
        var north = false;
        if j > 0u {
            north = open(c - p.nx);
        }
        out.y = face(north, here, c - p.nx, c, 1u);
    }
    faces[j * (p.nx + 1u) + i] = out;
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
                let bed = f32(bitcast<i32>(cells[c].x)) + meters(cells[c].y);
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
        let u = pow(s.h, 2.0 / 3.0) * sqrt(bounds[e.bound].slope) / bitcast<f32>(cells[c].z);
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
    let f = edge(s, e);
    let out = vec4(way * f.x, f.y, f.y, way * f.z);
    if axis == 0u {
        faces[e.node].x = out;
    } else {
        faces[e.node].y = out;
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
    let out = clock.dt / p.dx * (max(faces[n + 1u].x.x, 0.0) - min(faces[n].x.x, 0.0)
        + max(faces[n + p.nx + 1u].y.x, 0.0) - min(faces[n].y.x, 0.0));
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
        out.x = given(faces[f].x.x, i > 0u, i < p.nx, c - 1u, c);
    }
    if i < p.nx {
        out.y = given(faces[f].y.x, j > 0u, j < p.ny, c - p.nx, c);
    }
    return out;
}

fn units(mass: f32, share: f32) -> i32 {
    let v = mass * share * clock.dt / p.dx * (0.5 / UNIT);
    // Con la salida limitada, redondear al más cercano podría pasarse.
    return i32(select(round(v), trunc(v), share < 1.0));
}

fn moved_at(id: vec3<u32>) -> vec2<i32> {
    let f = faces[id.y * (p.nx + 1u) + id.x];
    let s = shares(id.x, id.y);
    return vec2(units(f.x.x, s.x), units(f.y.x, s.y));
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
    let w = faces[n];
    let e = faces[n + 1u].x;
    let s = faces[n + p.nx + 1u].y;
    let here = shares(id.x, id.y);
    let east = shares(id.x + 1u, id.y).x;
    let south = shares(id.x, id.y + 1u).y;
    // Pendiente de fondo dentro de la celda.
    let a = sides(c, 0u);
    let b = sides(c, 1u);
    let sx = 0.5 * G * (a.lo.h + a.hi.h) * ((a.hi.off - a.lo.off) - (a.hi.h - a.lo.h));
    let sy = 0.5 * G * (b.lo.h + b.hi.h) * ((b.hi.off - b.lo.off) - (b.hi.h - b.lo.h));
    let k = clock.dt / p.dx;
    let old = vec2(bitcast<f32>(state[c].y), bitcast<f32>(state[c].z));
    let q = old - k * vec2(
        (e.y - w.x.z + sx) + (s.w * south - w.y.w * here.y),
        (s.y - w.y.z + sy) + (e.w * east - w.x.w * here.x),
    );
    let manning = bitcast<f32>(cells[c].z);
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
        let depth = h + bitcast<f32>(s.w);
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
        for (var k = 0u; k < 9u; k++) {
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

/// Tirantes, en orden, para leerlos desde la CPU.
@compute @workgroup_size(64, 4)
fn pack_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < p.nx && id.y < p.ny {
        let c = id.y * p.nx + id.x;
        mail[c] = state[c].x;
    }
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

/// Tirantes y láminas retenidas después de la lluvia y la infiltración.
@compute @workgroup_size(64, 4)
fn unpack_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < p.nx && id.y < p.ny {
        let c = id.y * p.nx + id.x;
        swap_depth(c, mail[c]);
        result[c].w = mail[p.nx * p.ny + c];
    }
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
