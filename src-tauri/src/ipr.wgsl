@group(0) @binding(0) var<storage, read> film: array<vec4<f32>>;
@group(0) @binding(1) var<uniform> params: array<vec4<f32>, 77>;

struct AovPixel {
    albedo: vec4<f32>,
    groups: array<vec4<f32>, 4>,
}

@group(0) @binding(2) var<storage, read> guides: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> stats: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> aovs: array<AovPixel>;
// Gain per group, followed by view mode and sample budget.
@group(0) @binding(5) var<uniform> display: array<vec4<f32>, 2>;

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
    let index = p.y * size.x + p.x;
    let pixel = film[index];
    if pixel.a == 0.0 { return vec4(0.0, 0.0, 0.0, 1.0); }
    let mode = u32(display[1].x);
    let guide = guides[index];
    if mode == 1u { return vec4(aovs[index].albedo.rgb, 1.0); }
    if mode == 2u {
        return vec4(select(vec3(0.0), 0.5 + 0.5 * guide.rgb, guide.w >= 0.0), 1.0);
    }
    if mode == 3u {
        let depth = 1.0 / (1.0 + max(guide.w, 0.0) * params[0].w);
        return vec4(vec3(select(0.0, depth, guide.w >= 0.0)), 1.0);
    }
    if mode == 4u { return vec4(vec3(pixel.a / max(display[1].y, 1.0)), 1.0); }
    if mode == 5u {
        let variance = max(stats[index].rgb, vec3(0.0)) / max(pixel.a - 1.0, 1.0);
        return vec4(variance / (1.0 + variance), 1.0);
    }
    var rgb = pixel.rgb / pixel.a;
    if mode == 6u {
        rgb = vec3(0.0);
        for (var group = 0u; group < 4u; group += 1u) {
            rgb += aovs[index].groups[group].rgb * display[0][group];
        }
        rgb /= pixel.a;
    }
    rgb = max(rgb, vec3(0.0));
    return vec4(rgb / (vec3(1.0) + rgb), 1.0);
}
