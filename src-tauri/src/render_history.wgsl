struct AovPixel {
    albedo: vec4<f32>,
    groups: array<vec4<f32>, 4>,
}
struct Capture {
    size: vec2<u32>,
    padding: vec2<u32>,
    gains: vec4<f32>,
}
@group(0) @binding(0) var<storage, read> raw: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read> denoised: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> aovs: array<AovPixel>;
@group(0) @binding(3) var<uniform> capture: Capture;
@group(0) @binding(4) var<storage, read_write> snapshot: array<vec4<f32>>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= capture.size) { return; }
    let index = id.y * capture.size.x + id.x;
    let pixels = capture.size.x * capture.size.y;
    let film = raw[index];
    let count = max(film.a, 1.0);
    var mixed = vec3(0.0);
    for (var group = 0u; group < 4u; group += 1u) {
        mixed += aovs[index].groups[group].rgb * capture.gains[group];
    }
    snapshot[index] = vec4(film.rgb / count, 1.0);
    snapshot[index + pixels] = vec4(denoised[index].rgb, 1.0);
    snapshot[index + 2u * pixels] = vec4(mixed / count, 1.0);
}
