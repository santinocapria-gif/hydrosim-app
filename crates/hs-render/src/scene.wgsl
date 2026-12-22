// Escena 3D: terreno, fondo del modelo, agua, vectores, partículas, tubos,
// líneas, edificios y lluvia. Sólo lee resultados: el agua se dibuja únicamente
// en las celdas con tirante ≥ `water.x`.

struct Globals {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,       // xyz; w = tamaño de un píxel a distancia 1
    light: vec4<f32>,
    view: vec4<f32>,      // exageración, rango de cotas, equidistancia, largo de vida
    grid: vec4<f32>,      // x0, y0 (esquina noroeste, local), celda, velocidad tope
    cells: vec4<u32>,     // nx, ny, paso de vectores, bits (1 = fondo, 2 = color por velocidad, 4 = aspecto real)
    water: vec4<f32>,     // tirante mínimo, tope de escala, opacidad, posición entre instantes
    motion: vec4<f32>,    // segundos simulados por subpaso, segundos reales, subpasos, -
    fx: vec4<f32>,        // reloj de animación (s), lluvia de 0 a 1, lado de la caja de lluvia, -
    rain_box: vec4<f32>,  // centro de la caja de lluvia (con exageración), -
    water_stops: array<vec4<f32>, 7>,
    ground_stops: array<vec4<f32>, 5>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var bed: texture_2d<f32>;
// tirante, velocidad este, velocidad norte
@group(0) @binding(2) var state_a: texture_2d<f32>;
@group(0) @binding(3) var state_b: texture_2d<f32>;

const NO_CELL = -1e29;
const CHUNK = 128u;

fn exag(p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(p.xy, p.z * g.view.x);
}

fn project(p: vec3<f32>) -> vec4<f32> {
    return g.view_proj * vec4<f32>(p, 1.0);
}

fn pixel_at(p: vec3<f32>) -> f32 {
    return distance(g.eye.xyz, p) * g.eye.w;
}

// Misma posición en pantalla, con la profundidad de un punto más cercano: lo
// dibujado sobre una superficie no se entierra en ella.
fn project_lifted(p: vec3<f32>, off: f32) -> vec4<f32> {
    let to = g.eye.xyz - p;
    let d = length(to);
    let c = project(p);
    let q = project(p + to / d * min(off, 0.5 * d));
    return vec4<f32>(c.xy, q.z / q.w * c.w, c.w);
}

fn hidden() -> vec4<f32> {
    return vec4<f32>(0.0, 0.0, 2.0, 1.0);
}

fn inside(c: vec2<i32>) -> bool {
    return all(c >= vec2<i32>(0)) && all(c < vec2<i32>(g.cells.xy));
}

fn bed_at(c: vec2<i32>) -> f32 {
    if (!inside(c)) { return -1e30; }
    return textureLoad(bed, c, 0).x;
}

// Tirante y velocidad; tirante -1 fuera de las celdas activas.
fn state_at(c: vec2<i32>) -> vec3<f32> {
    if (bed_at(c) < NO_CELL) { return vec3<f32>(-1.0, 0.0, 0.0); }
    let a = textureLoad(state_a, c, 0).xyz;
    if (g.water.w <= 0.0) { return a; }
    return mix(a, textureLoad(state_b, c, 0).xyz, g.water.w);
}

fn wet(s: vec3<f32>) -> bool {
    return s.x >= g.water.x;
}

fn cell_xy(c: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(g.grid.x + c.x * g.grid.z, g.grid.y - c.y * g.grid.z);
}

fn cell_of(xy: vec2<f32>) -> vec2<i32> {
    return vec2<i32>(floor(vec2<f32>(xy.x - g.grid.x, g.grid.y - xy.y) / g.grid.z));
}

fn ground_color(z: f32, normal: vec3<f32>, dz: f32) -> vec3<f32> {
    let x = clamp(z / max(g.view.y, 1e-3), 0.0, 1.0) * 4.0;
    let k = u32(min(floor(x), 3.0));
    let base = mix(g.ground_stops[k].xyz, g.ground_stops[k + 1u].xyz, x - f32(k));
    let diff = max(dot(normalize(normal), g.light.xyz), 0.0);
    var col = base * (0.35 + 0.65 * diff);
    let step = g.view.z;
    if (step > 0.0) {
        let f = fract(z / step);
        let line = 1.0 - smoothstep(0.0, max(dz / step, 1e-6) * 1.2, min(f, 1.0 - f));
        col = mix(col, vec3<f32>(0.12), line * 0.6);
    }
    return col;
}

// ------------------------------------------------------------------ terreno

struct GroundOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) ok: f32,     // menos de 1 en triángulos con algún punto sin dato
};

struct Ground {
    corner: vec2<f32>,    // primer punto, local
    cell: vec2<f32>,
    size: vec2<i32>,
    reach: f32,           // alcance del nivel más fino
    above: f32,           // altura de la cámara fuera de las cotas del terreno
};

@group(1) @binding(1) var<uniform> t: Ground;
@group(1) @binding(2) var heights: texture_2d<f32>;

const TILE = 64u;
// Tramo final del alcance en que un nivel toma la forma del siguiente.
const MORPH = 0.14;

struct Spot {
    p: vec3<f32>,
    grad: vec2<f32>,
    ok: f32,
};

// Punto del terreno y su pendiente, medida con los vecinos a `s` celdas.
fn spot(at: vec2<i32>, s: i32) -> Spot {
    let last = t.size - 1;
    let c = min(at, last);
    var o: Spot;
    let xy = t.corner + vec2<f32>(c * vec2<i32>(1, -1)) * t.cell;
    let z = textureLoad(heights, c, 0).x;
    o.p = vec3<f32>(xy, z);
    if (z < NO_CELL) {
        o.p.z = 0.0;
        return o;
    }
    o.ok = 1.0;
    for (var k = 0; k < 2; k++) {
        var a = c;
        var b = c;
        a[k] = max(c[k] - s, 0);
        b[k] = min(c[k] + s, last[k]);
        var za = textureLoad(heights, a, 0).x;
        var zb = textureLoad(heights, b, 0).x;
        if (za < NO_CELL) { a = c; za = z; }
        if (zb < NO_CELL) { b = c; zb = z; }
        if (b[k] > a[k]) { o.grad[k] = (zb - za) / (f32(b[k] - a[k]) * t.cell[k]); }
    }
    // Las filas crecen hacia el sur.
    o.grad.y = -o.grad.y;
    return o;
}

@vertex
fn terrain_vs(
    @builtin(vertex_index) v: u32,
    @location(0) at: vec2<u32>,
    @location(1) step: u32,
    @location(2) top: u32,
) -> GroundOut {
    let k = vec2<u32>(v % (TILE + 1u), v / (TILE + 1u));
    let s = i32(step);
    var a = spot(vec2<i32>(at + k * step), s);
    let d = length(vec3<f32>(a.p.xy - g.eye.xy, t.above)) / (t.reach * f32(step));
    let m = select(clamp((d - 1.0) / MORPH + 1.0, 0.0, 1.0), 0.0, top == 1u);
    if (m > 0.0) {
        let b = spot(vec2<i32>(at + (k & vec2<u32>(~1u)) * step), 2 * s);
        a.p = mix(a.p, b.p, m);
        a.grad = mix(a.grad, b.grad, m);
        a.ok = select(a.ok * b.ok, b.ok, m == 1.0);
    }
    var o: GroundOut;
    o.clip = project(exag(a.p));
    o.pos = a.p;
    o.normal = vec3<f32>(-a.grad * g.view.x, 1.0);
    o.ok = a.ok;
    return o;
}

@fragment
fn terrain_fs(i: GroundOut) -> @location(0) vec4<f32> {
    let dz = fwidth(i.pos.z);
    if (i.ok < 0.9999) { discard; }
    // Donde hay fondo del modelo se ve ese, no los dos superpuestos.
    if ((g.cells.w & 1u) != 0u && bed_at(cell_of(i.pos.xy)) > NO_CELL) { discard; }
    return vec4<f32>(ground_color(i.pos.z, i.normal, dz), 1.0);
}

// ----------------------------------------------------------- malla del modelo
// Los vértices son esquinas de celda. Una esquina promedia sólo las celdas que
// la tocan y participan (activas o mojadas), y cada fragmento usa los valores
// exactos de su celda.

struct Corner {
    cell: vec2<i32>,
    xy: vec2<f32>,
};

fn corner(v: u32, chunk: u32) -> Corner {
    let nx = (g.cells.x + CHUNK - 1u) / CHUNK;
    let origin = vec2<u32>(chunk % nx, chunk / nx) * CHUNK;
    let c = min(origin + vec2<u32>(v % (CHUNK + 1u), v / (CHUNK + 1u)), g.cells.xy);
    return Corner(vec2<i32>(c), cell_xy(vec2<f32>(c)));
}

struct Mean {
    z: f32,
    grad: vec2<f32>,
    n: f32,
};

// Promedio y pendiente a partir de las cuatro celdas: NO, NE, SO, SE.
fn mean(z: vec4<f32>, on: vec4<f32>) -> Mean {
    let n = dot(on, vec4<f32>(1.0));
    if (n == 0.0) { return Mean(0.0, vec2<f32>(0.0), 0.0); }
    let v = z * on;
    let w = on.xz; let e = on.yw; let no = on.xy; let s = on.zw;
    var grad = vec2<f32>(0.0);
    if (w.x + w.y > 0.0 && e.x + e.y > 0.0) {
        grad.x = ((v.y + v.w) / (e.x + e.y) - (v.x + v.z) / (w.x + w.y)) / g.grid.z;
    }
    if (no.x + no.y > 0.0 && s.x + s.y > 0.0) {
        grad.y = ((v.x + v.y) / (no.x + no.y) - (v.z + v.w) / (s.x + s.y)) / g.grid.z;
    }
    return Mean(dot(v, vec4<f32>(1.0)) / n, grad, n);
}

const AROUND = array<vec2<i32>, 4>(vec2(-1, -1), vec2(0, -1), vec2(-1, 0), vec2(0, 0));

fn bed_mean(c: vec2<i32>) -> Mean {
    var z = vec4<f32>(0.0);
    var on = vec4<f32>(0.0);
    for (var k = 0; k < 4; k++) {
        let b = bed_at(c + AROUND[k]);
        if (b > NO_CELL) { z[k] = b; on[k] = 1.0; }
    }
    return mean(z, on);
}

struct CellOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) @interpolate(flat) cell: vec2<i32>,
};

fn cell_out(c: Corner, m: Mean) -> CellOut {
    var o: CellOut;
    o.pos = vec3<f32>(c.xy, m.z);
    o.clip = project(exag(o.pos));
    o.normal = vec3<f32>(-m.grad * g.view.x, 1.0);
    // El primer vértice de cada triángulo es la esquina noroeste de su celda.
    o.cell = c.cell;
    return o;
}

@vertex
fn bed_vs(@builtin(vertex_index) v: u32, @builtin(instance_index) k: u32) -> CellOut {
    let c = corner(v, k);
    return cell_out(c, bed_mean(c.cell));
}

@fragment
fn bed_fs(i: CellOut) -> @location(0) vec4<f32> {
    let dz = fwidth(i.pos.z);
    if (bed_at(i.cell) < NO_CELL) { discard; }
    return vec4<f32>(ground_color(i.pos.z, i.normal, dz), 1.0);
}

@vertex
fn water_vs(@builtin(vertex_index) v: u32, @builtin(instance_index) k: u32) -> CellOut {
    let c = corner(v, k);
    var z = vec4<f32>(0.0);
    var on = vec4<f32>(0.0);
    for (var q = 0; q < 4; q++) {
        let n = c.cell + AROUND[q];
        let s = state_at(n);
        if (wet(s)) { z[q] = bed_at(n) + s.x; on[q] = 1.0; }
    }
    var m = mean(z, on);
    if (m.n == 0.0) { m = bed_mean(c.cell); }
    return cell_out(c, m);
}

fn water_color(v: f32) -> vec3<f32> {
    let x = clamp(v / max(g.water.y, 1e-9), 0.0, 1.0) * 6.0;
    let k = u32(min(floor(x), 5.0));
    return mix(g.water_stops[k].xyz, g.water_stops[k + 1u].xyz, x - f32(k));
}

@fragment
fn water_fs(i: CellOut) -> @location(0) vec4<f32> {
    let s = state_at(i.cell);
    if (!wet(s)) { discard; }
    if ((g.cells.w & 4u) != 0u) { return real_water(i.pos, normalize(i.normal)); }
    var v = s.x;
    if ((g.cells.w & 2u) != 0u) { v = length(s.yz); }
    // Relieve tenue: el color tiene que poder leerse contra la escala.
    let diff = dot(normalize(i.normal), g.light.xyz) / g.light.z;
    let shade = clamp(1.0 + 0.6 * (diff - 1.0), 0.75, 1.15);
    return vec4<f32>(min(water_color(v) * shade, vec3<f32>(1.0)), g.water.z);
}

// ------------------------------------------------------ agua de aspecto real
// Efecto visual. Las ondas corren en la dirección del agua y más rápido donde
// la velocidad calculada es mayor, pero su tamaño se adapta a la distancia
// para que se vean: ni la forma ni la rapidez son una medida.

fn hash(v: vec3<i32>) -> vec3<f32> {
    var u = vec3<u32>(v) * 1664525u + 1013904223u;
    u.x += u.y * u.z; u.y += u.z * u.x; u.z += u.x * u.y;
    u ^= u >> vec3<u32>(16u);
    u.x += u.y * u.z; u.y += u.z * u.x; u.z += u.x * u.y;
    return vec3<f32>(u >> vec3<u32>(8u)) / 16777216.0;
}

// Ruido suave de 0 a 1 y su gradiente.
fn noise(p: vec2<f32>, layer: i32) -> vec3<f32> {
    let c = floor(p);
    let f = p - c;
    let k = vec2<i32>(c);
    let a = hash(vec3<i32>(k, layer)).x;
    let b = hash(vec3<i32>(k + vec2<i32>(1, 0), layer)).x;
    let d = hash(vec3<i32>(k + vec2<i32>(0, 1), layer)).x;
    let e = hash(vec3<i32>(k + vec2<i32>(1, 1), layer)).x;
    let u = f * f * (3.0 - 2.0 * f);
    let du = 6.0 * f * (1.0 - f);
    let m = a - b - d + e;
    return vec3<f32>(
        a + (b - a) * u.x + (d - a) * u.y + m * u.x * u.y,
        du * (vec2<f32>(b - a, d - a) + m * u.yx),
    );
}

const FLOW_PERIOD = 1.6;

// Ondas alargadas en la dirección del agua, de `size` metros. Dos copias que
// se arrastran y se relevan: el dibujo corre sin deformarse con el tiempo.
fn streaks(xy: vec2<f32>, dir: vec2<f32>, rate: f32, size: f32, layer: i32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let p = xy / size;
    for (var k = 0; k < 2; k++) {
        let c = g.fx.x / FLOW_PERIOD + 0.5 * f32(k);
        let f = fract(c);
        let weight = 1.0 - abs(2.0 * f - 1.0);
        // Cada relevo usa otro dibujo: no se nota la repetición.
        let q = p - dir * rate * FLOW_PERIOD * (f - 0.5) + vec2<f32>(17.3, 9.1) * f32(k);
        let l = layer * 1024 + (i32(floor(c)) % 512) * 2 + k;
        for (var j = -1; j <= 1; j++) {
            sum += noise(q + dir * f32(j) * 0.8, l) * weight / 3.0;
        }
    }
    return sum;
}

// Anillos de las gotas al caer sobre el agua: pendiente que agregan.
fn drops(xy: vec2<f32>, size: f32, rain: f32) -> vec2<f32> {
    var sum = vec2<f32>(0.0);
    for (var k = 0; k < 2; k++) {
        let p = xy / size + 0.5 * f32(k);
        let c = vec2<i32>(floor(p));
        let t = g.fx.x * 1.5 + hash(vec3<i32>(c, 70 + k)).x;
        let h = hash(vec3<i32>(c, 100 + k + 2 * (i32(floor(t)) % 4096)));
        if (h.z > rain) { continue; }
        let to = fract(p) - 0.5 - (h.xy - 0.5) * 0.3;
        let d = length(to);
        let age = fract(t);
        let x = (d - 0.34 * age) / 0.05;
        sum += to / max(d, 1e-3) * x * exp(-x * x) * (1.0 - age);
    }
    return sum;
}

fn sky(up: f32) -> vec3<f32> {
    let c = mix(vec3<f32>(0.78, 0.85, 0.90), vec3<f32>(0.32, 0.52, 0.74), sqrt(clamp(up, 0.0, 1.0)));
    return mix(c, vec3<f32>(0.50, 0.55, 0.60), 0.7 * g.fx.y);
}

fn real_water(pos: vec3<f32>, normal: vec3<f32>) -> vec4<f32> {
    // Tirante, velocidad y parte mojada, bilineales entre centros de celda.
    let q = vec2<f32>(pos.x - g.grid.x, g.grid.y - pos.y) / g.grid.z - 0.5;
    let c = floor(q);
    let f = q - c;
    var sum = vec3<f32>(0.0);
    var on = 0.0;
    var domain = 0.0;
    for (var k = 0; k < 4; k++) {
        let d = vec2<i32>(k & 1, k >> 1);
        let s = state_at(vec2<i32>(c) + d);
        let t = mix(1.0 - f, f, vec2<f32>(d));
        let w = t.x * t.y;
        // Un edificio o el borde del modelo no son una orilla.
        if (s.x >= 0.0) { domain += w; }
        if (wet(s)) { sum += s * w; on += w; }
    }
    let s = sum / max(on, 1e-6);
    // La orilla se desvanece dentro de la última celda mojada, nunca afuera.
    let shore = smoothstep(0.5, 0.95, on / max(domain, 1e-6))
        * mix(0.6, 1.0, smoothstep(1.0, 2.5, s.x / g.water.x));

    let speed = length(s.yz);
    let fast = clamp(speed / g.grid.w, 0.0, 1.0);
    let dir = s.yz / max(speed, 1e-6);
    let rate = 1.7 * sqrt(fast) * smoothstep(0.0, MIN_SPEED, speed);
    // Tamaño de onda según la distancia, sin saltos entre uno y el siguiente.
    let eye = g.eye.xyz - exag(pos);
    let px = length(eye) * g.eye.w;
    let level = log2(max(12.0 * px, 0.25));
    let low = floor(level);
    let wave = mix(
        streaks(pos.xy, dir, rate, exp2(low), i32(low) + 8),
        streaks(pos.xy, dir, rate, exp2(low + 1.0), i32(low) + 9),
        level - low,
    );

    let size = exp2(ceil(log2(max(16.0 * px, 0.2))));
    let ripple = drops(pos.xy, size, g.fx.y) * 0.8 * step(0.001, g.fx.y)
        * (1.0 - smoothstep(4.0, 16.0, size));
    let n = normalize(normal + vec3<f32>(-wave.yz * mix(0.10, 0.30, fast) - ripple, 0.0));
    let view = normalize(eye);
    let facing = max(dot(n, view), 0.0);
    let fresnel = 0.03 + 0.97 * pow(1.0 - facing, 5.0);
    let mirror = reflect(-view, n);
    let sun = pow(max(dot(mirror, g.light.xyz), 0.0), 180.0) * 0.9 * (1.0 - 0.8 * g.fx.y);

    // Más hondo: más oscuro y menos transparente.
    let deep = 1.0 - exp(-2.5 * s.x / max(g.water.y, 1e-3));
    let light = 0.65 + 0.35 * max(dot(n, g.light.xyz), 0.0) / g.light.z;
    let body = mix(vec3<f32>(0.22, 0.47, 0.56), vec3<f32>(0.02, 0.15, 0.28), deep) * light;
    let foam = smoothstep(0.51, 0.80, wave.x) * mix(0.32, 0.80, fast) * step(MIN_SPEED, speed);
    var col = mix(body, sky(mirror.z), fresnel) + sun;
    col = mix(col, vec3<f32>(0.90, 0.95, 0.97), foam);
    let alpha = max(mix(0.48, 0.95, deep), max(max(fresnel, foam), min(sun, 1.0)));
    return vec4<f32>(min(col, vec3<f32>(1.0)), alpha * shore * g.water.z);
}

// ------------------------------------------------------------------- lluvia
// Efecto visual: la cantidad de gotas sigue a la intensidad de la tormenta. No
// son gotas a escala, no mojan ni intervienen en el cálculo.

@vertex
fn rain_vs(@builtin(vertex_index) v: u32, @builtin(instance_index) k: u32) -> FlatOut {
    var o: FlatOut;
    let h = hash(vec3<i32>(i32(k), 11, 5));
    let j = hash(vec3<i32>(i32(k), 23, 7));
    let side = g.fx.z;
    let fall = vec3<f32>(0.10, 0.05, -1.0);
    // Al mover la cámara las gotas quedan en su lugar y la caja las recicla.
    let at = h + fall * g.fx.x * (1.0 + 0.4 * j.x) - g.rain_box.xyz / side;
    let head = g.rain_box.xyz + (fract(at) - 0.5) * side;
    let tail = head - fall * side * (0.012 + 0.022 * g.fx.y) * (0.7 + 0.6 * j.y);
    let end = array<u32, 6>(0u, 0u, 1u, 0u, 1u, 1u)[v];
    let edge = array<f32, 6>(-1.0, 1.0, 1.0, -1.0, 1.0, -1.0)[v];
    let p = select(head, tail, end == 1u);
    let d = distance(g.eye.xyz, head);
    let near = d / side;
    let n = normalize(cross(tail - head, g.eye.xyz - p) + vec3<f32>(1e-9, 0.0, 0.0));
    let px = pixel_at(p) * clamp(0.35 / near, 0.5, 1.3);
    o.clip = project(p + n * edge * px);
    let fade = smoothstep(0.04, 0.15, near) * (0.28 + 0.24 * g.fx.y);
    o.color = vec4<f32>(0.80, 0.87, 0.94, select(1.0, 0.1, end == 1u) * fade);
    return o;
}

// Velo gris de un aguacero, sobre toda la imagen.
@vertex
fn veil_vs(@builtin(vertex_index) v: u32) -> FlatOut {
    let p = vec2<f32>(f32(v & 1u), f32(v >> 1u)) * 4.0 - 1.0;
    return FlatOut(vec4<f32>(p, 1.0, 1.0), vec4<f32>(0.52, 0.57, 0.62, 0.20 * g.fx.y));
}

// ----------------------------------------------------------------- vectores
// Una flecha cada `cells.z` celdas, con el valor exacto de la celda central.

struct FlatOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

const MIN_SPEED = 0.01;

const ARROW = array<vec2<f32>, 9>(
    vec2(-0.5, -0.05), vec2(0.15, -0.05), vec2(0.15, 0.05),
    vec2(-0.5, -0.05), vec2(0.15, 0.05), vec2(-0.5, 0.05),
    vec2(0.15, -0.17), vec2(0.5, 0.0), vec2(0.15, 0.17),
);

@vertex
fn vector_vs(@builtin(vertex_index) v: u32, @builtin(instance_index) k: u32) -> FlatOut {
    var o: FlatOut;
    o.clip = hidden();
    o.color = vec4<f32>(0.03, 0.05, 0.08, 1.0);
    let s = g.cells.z;
    let cols = (g.cells.x + s - 1u) / s;
    let c = min(vec2<u32>(k % cols, k / cols) * s + vec2<u32>(s / 2u), g.cells.xy - 1u);
    let cell = vec2<i32>(c);
    let q = state_at(cell);
    let speed = length(q.yz);
    if (!wet(q) || speed < MIN_SPEED) { return o; }
    let size = f32(s) * g.grid.z * 0.95;
    let dir = q.yz / speed;
    let a = ARROW[v];
    let len = size * clamp(speed / g.grid.w, 0.2, 1.0);
    let xy = cell_xy(vec2<f32>(c) + 0.5) + dir * a.x * len
        + vec2<f32>(-dir.y, dir.x) * a.y * mix(len, size, 0.3);
    let p = exag(vec3<f32>(xy, bed_at(cell) + q.x));
    o.clip = project_lifted(p, size);
    return o;
}

@fragment
fn flat_fs(i: FlatOut) -> @location(0) vec4<f32> {
    return i.color;
}

// --------------------------------------------------------------- partículas
// Trazadores sin masa: avanzan con la velocidad del agua durante el tiempo
// simulado. Nacen y viven sólo en celdas mojadas.

struct Particle {
    pos: vec2<f32>,   // en celdas, desde la esquina noroeste
    vel: vec2<f32>,   // m/s, este y norte
    age: f32,
    life: f32,        // segundos reales; 0 = apagada
    seed: u32,
    pad: u32,
};

@group(1) @binding(0) var<storage, read_write> particles: array<Particle>;

fn next(seed: ptr<function, u32>) -> f32 {
    let s = *seed * 747796405u + 2891336453u;
    *seed = s;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return f32(((w >> 22u) ^ w) >> 8u) / 16777216.0;
}

// Velocidad bilineal entre centros de celdas mojadas; z = 0 en seco.
fn velocity(p: vec2<f32>) -> vec3<f32> {
    if (!wet(state_at(vec2<i32>(floor(p))))) { return vec3<f32>(0.0); }
    let q = p - 0.5;
    let c = floor(q);
    let f = q - c;
    var sum = vec2<f32>(0.0);
    var weight = 0.0;
    for (var k = 0; k < 4; k++) {
        let d = vec2<i32>(k & 1, k >> 1);
        let s = state_at(vec2<i32>(c) + d);
        if (wet(s)) {
            let t = mix(1.0 - f, f, vec2<f32>(d));
            sum += s.yz * t.x * t.y;
            weight += t.x * t.y;
        }
    }
    return vec3<f32>(sum / max(weight, 1e-6), 1.0);
}

@compute @workgroup_size(64)
fn particle_cs(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&particles)) { return; }
    var p = particles[id.x];
    p.age += g.motion.y;
    if (p.age >= p.life) {
        p.life = 0.0;
        p.age = 0.0;
        var seed = p.seed;
        for (var k = 0; k < 12; k++) {
            let q = vec2<f32>(next(&seed), next(&seed)) * vec2<f32>(g.cells.xy);
            let v = velocity(q);
            if (v.z > 0.0 && length(v.xy) >= MIN_SPEED) {
                p.pos = q;
                p.vel = v.xy;
                p.life = g.view.w * (0.4 + 0.6 * next(&seed));
                break;
            }
        }
        p.seed = seed;
    } else {
        let h = g.motion.x / g.grid.z;
        for (var k = 0; k < i32(g.motion.z); k++) {
            // Punto medio.
            let a = velocity(p.pos);
            let b = velocity(p.pos + vec2<f32>(a.x, -a.y) * h * 0.5);
            let v = select(a, b, b.z > 0.0);
            let q = p.pos + vec2<f32>(v.x, -v.y) * h;
            if (velocity(q).z == 0.0) {
                p.life = 0.0;
                break;
            }
            p.pos = q;
            p.vel = v.xy;
        }
        if (g.motion.x == 0.0 && velocity(p.pos).z == 0.0) { p.life = 0.0; }
    }
    particles[id.x] = p;
}

@vertex
fn particle_vs(
    @builtin(vertex_index) v: u32,
    @location(0) pos: vec2<f32>,
    @location(1) vel: vec2<f32>,
    @location(2) age: vec2<f32>,
) -> FlatOut {
    var o: FlatOut;
    o.clip = hidden();
    let speed = length(vel);
    if (age.y <= 0.0 || speed <= 0.0) { return o; }
    let cell = vec2<i32>(floor(pos));
    let s = state_at(cell);
    if (!wet(s)) { return o; }
    let head = exag(vec3<f32>(cell_xy(pos), bed_at(cell) + s.x));
    let px = pixel_at(head);
    let len = max(2.0 * g.grid.z, 16.0 * px) * clamp(speed / g.grid.w, 0.15, 1.0);
    // La estela no sale del agua: se acorta hasta caer en una celda mojada.
    var tail = head;
    for (var k = 1.0; k > 0.1; k *= 0.5) {
        let xy = head.xy - vel / speed * len * k;
        let c = cell_of(xy);
        let q = state_at(c);
        if (wet(q)) {
            tail = vec3<f32>(xy, (bed_at(c) + q.x) * g.view.x);
            break;
        }
    }
    if (all(tail == head)) { return o; }
    let end = array<u32, 6>(0u, 0u, 1u, 0u, 1u, 1u)[v];
    let side = array<f32, 6>(-1.0, 1.0, 1.0, -1.0, 1.0, -1.0)[v];
    let p = select(head, tail, end == 1u);
    let n = normalize(cross(head - tail, g.eye.xyz - head) + vec3<f32>(0.0, 0.0, 1e-9));
    o.clip = project_lifted(p + n * side * px * 0.8, 2.0 * g.grid.z + 4.0 * px);
    let fade = min(1.0, 4.0 * min(age.x, age.y - age.x) / age.y + 0.1);
    o.color = vec4<f32>(1.0, 1.0, 1.0, select(0.9, 0.0, end == 1u) * fade);
    return o;
}

// ------------------------------------------------------------ tubos y líneas

struct Rod {
    @location(0) a: vec3<f32>,
    @location(1) radius: f32,
    @location(2) b: vec3<f32>,
    @location(3) min_px: f32,
    @location(4) color: vec4<f32>,
};

struct RodOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
};

const SIDES = 12u;

// 72 vértices de pared y 36 por tapa.
@vertex
fn rod_vs(@builtin(vertex_index) v: u32, r: Rod) -> RodOut {
    let ends = array<vec3<f32>, 2>(exag(r.a), exag(r.b));
    let axis = normalize(ends[1] - ends[0] + vec3<f32>(0.0, 0.0, 1e-6));
    let e1 = normalize(cross(axis, select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(axis.z) > 0.9)));
    let e2 = cross(axis, e1);
    let tri = v / 3u;
    let k = v % 3u;
    var side = 0u;
    var end = 0u;
    var rim = true;
    var normal = vec3<f32>(0.0);
    if (v < SIDES * 6u) {
        let q = v % 6u;
        side = v / 6u + array<u32, 6>(0u, 1u, 1u, 0u, 1u, 0u)[q];
        end = array<u32, 6>(0u, 0u, 1u, 0u, 1u, 1u)[q];
    } else {
        let t = tri - SIDES * 2u;
        end = t / SIDES;
        side = t % SIDES + select(0u, 1u, k == 2u);
        rim = k != 0u;
        normal = axis * (f32(end) * 2.0 - 1.0);
    }
    let ang = f32(side % SIDES) / f32(SIDES) * 6.2831853;
    let radial = e1 * cos(ang) + e2 * sin(ang);
    let c = ends[end];
    var o: RodOut;
    o.pos = c + select(vec3<f32>(0.0), radial * max(r.radius, r.min_px * pixel_at(c)), rim);
    o.normal = select(normal, radial, v < SIDES * 6u);
    o.clip = project(o.pos);
    o.color = r.color;
    return o;
}

@fragment
fn rod_fs(i: RodOut) -> @location(0) vec4<f32> {
    let n = normalize(i.normal);
    // Una sola capa por píxel: las caras de atrás no se mezclan.
    if (dot(n, g.eye.xyz - i.pos) < 0.0) { discard; }
    let diff = max(dot(n, g.light.xyz), 0.0);
    return vec4<f32>(i.color.xyz * (0.6 + 0.4 * diff), i.color.w);
}

@vertex
fn line_vs(@builtin(vertex_index) v: u32, r: Rod) -> FlatOut {
    let a = exag(r.a);
    let b = exag(r.b);
    let end = array<u32, 6>(0u, 0u, 1u, 0u, 1u, 1u)[v];
    let side = array<f32, 6>(-1.0, 1.0, 1.0, -1.0, 1.0, -1.0)[v];
    let p = select(a, b, end == 1u);
    let px = pixel_at(p);
    let n = normalize(cross(b - a, g.eye.xyz - p) + vec3<f32>(0.0, 0.0, 1e-9));
    var o: FlatOut;
    o.clip = project_lifted(p + n * side * r.min_px * px, r.radius + 4.0 * px);
    o.color = r.color;
    return o;
}

// ----------------------------------------------------------------- edificios

struct SolidOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
};

@vertex
fn solid_vs(@location(0) pos: vec3<f32>, @location(1) normal: vec3<f32>) -> SolidOut {
    return SolidOut(project(exag(pos)), normal);
}

@fragment
fn solid_fs(i: SolidOut) -> @location(0) vec4<f32> {
    let diff = max(dot(normalize(i.normal), g.light.xyz), 0.0);
    return vec4<f32>(vec3<f32>(0.62, 0.60, 0.57) * (0.45 + 0.55 * diff), 1.0);
}
