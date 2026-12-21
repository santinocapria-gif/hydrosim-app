// Terreno: color hipsométrico + iluminación difusa con normal exagerada.

struct Uniforms {
    view_proj: mat4x4<f32>,
    light_dir: vec4<f32>,   // xyz normalizado
    params: vec4<f32>,      // x = exageración, y = z_range, z = líneas cada (m) o 0, w = sin uso
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) grad: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) z: f32,
    @location(1) normal: vec3<f32>,
};

@vertex
fn vs_main(v: VsIn) -> VsOut {
    let ex = u.params.x;
    var o: VsOut;
    o.clip = u.view_proj * vec4<f32>(v.pos.x, v.pos.y, v.pos.z * ex, 1.0);
    o.z = v.pos.z;
    o.normal = normalize(vec3<f32>(-v.grad.x * ex, -v.grad.y * ex, 1.0));
    return o;
}

fn ramp(t: f32) -> vec3<f32> {
    let c0 = vec3<f32>(0.20, 0.33, 0.26);
    let c1 = vec3<f32>(0.42, 0.52, 0.33);
    let c2 = vec3<f32>(0.69, 0.66, 0.46);
    let c3 = vec3<f32>(0.63, 0.52, 0.40);
    let c4 = vec3<f32>(0.88, 0.86, 0.83);
    let x = clamp(t, 0.0, 1.0) * 4.0;
    if (x < 1.0) { return mix(c0, c1, x); }
    if (x < 2.0) { return mix(c1, c2, x - 1.0); }
    if (x < 3.0) { return mix(c2, c3, x - 2.0); }
    return mix(c3, c4, x - 3.0);
}

@fragment
fn fs_main(i: VsOut) -> @location(0) vec4<f32> {
    let t = i.z / max(u.params.y, 1e-3);
    let base = ramp(t);
    let diff = max(dot(normalize(i.normal), u.light_dir.xyz), 0.0);
    var col = base * (0.35 + 0.65 * diff);
    // curvas de nivel opcionales
    let step = u.params.z;
    if (step > 0.0) {
        let f = fract(i.z / step);
        let w = fwidth(i.z / step);
        let line = 1.0 - smoothstep(0.0, w * 1.2, min(f, 1.0 - f));
        col = mix(col, vec3<f32>(0.12, 0.12, 0.12), line * 0.6);
    }
    return vec4<f32>(col, 1.0);
}
