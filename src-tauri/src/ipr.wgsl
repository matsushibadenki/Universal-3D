@group(0) @binding(0) var<storage, read> film: array<vec4<f32>>;
@group(0) @binding(1) var<uniform> params: array<vec4<f32>, 76>;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2(f32((index << 1u) & 2u), f32(index & 2u));
    return Vertex(vec4(uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0), uv);
}

@fragment
fn fragment_main(vertex: Vertex) -> @location(0) vec4<f32> {
    let size = vec2(u32(params[2].w), u32(params[3].w));
    let p = min(vec2<u32>(clamp(vertex.uv, vec2(0.0), vec2(1.0)) * vec2<f32>(size)), size - vec2(1u));
    let pixel = film[p.y * size.x + p.x];
    let rgb = max(pixel.rgb / max(pixel.a, 1.0), vec3(0.0));
    let mapped = rgb / (vec3(1.0) + rgb);
    return vec4(mapped, 1.0);
}
