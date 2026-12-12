@group(0) @binding(0) var<storage, read> snapshot: array<vec4<f32>>;
@group(0) @binding(1) var<uniform> info: vec4<u32>;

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
    let p = min(vec2<u32>(clamp(vertex.uv, vec2(0.0), vec2(1.0)) * vec2<f32>(info.xy)), info.xy - vec2(1u));
    let index = p.y * info.x + p.x + info.z * info.x * info.y;
    let rgb = max(snapshot[index].rgb, vec3(0.0));
    return vec4(rgb / (1.0 + rgb), 1.0);
}
