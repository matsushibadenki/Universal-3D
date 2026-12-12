// A joint bilateral filter over the normalized, scene-linear film.
@group(0) @binding(0) var<storage, read> raw_film: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read> surface_guides: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> params: array<vec4<f32>, 77>;
@group(0) @binding(3) var<storage, read_write> filtered_film: array<vec4<f32>>;

fn color(index: u32) -> vec3<f32> {
    let pixel = raw_film[index];
    return pixel.rgb / max(pixel.a, 1.0);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(u32(params[2].w), u32(params[3].w));
    let region = vec4<u32>(params[76]);
    if any(id.xy >= region.zw) { return; }
    let pixel = id.xy + region.xy;
    let center_index = pixel.y * size.x + pixel.x;
    let center = color(center_index);
    let guide = surface_guides[center_index];
    var sum = vec3(0.0);
    var weights = 0.0;
    for (var dy = -2; dy <= 2; dy += 1) {
        for (var dx = -2; dx <= 2; dx += 1) {
            let position = vec2<i32>(pixel) + vec2(dx, dy);
            if any(position < vec2<i32>(region.xy)) || any(position >= vec2<i32>(region.xy + region.zw)) { continue; }
            let index = u32(position.y) * size.x + u32(position.x);
            let neighbor = surface_guides[index];
            if (guide.w < 0.0) != (neighbor.w < 0.0) { continue; }
            var weight = exp(-f32(dx * dx + dy * dy) * 0.22);
            if guide.w >= 0.0 && index != center_index {
                let depth_scale = max(0.005, 0.025 * guide.w);
                let depth_delta = (guide.w - neighbor.w) / depth_scale;
                weight *= exp(-depth_delta * depth_delta)
                    * pow(max(dot(guide.xyz, neighbor.xyz), 0.0), 24.0);
            }
            let adjacent = color(index);
            let difference = (adjacent - center) / (vec3(0.08) + max(abs(adjacent), abs(center)));
            weight *= exp(-2.0 * dot(difference, difference));
            sum += adjacent * weight;
            weights += weight;
        }
    }
    // The center always contributes. Store a normalized linear RGB value.
    filtered_film[center_index] = vec4(sum / weights, 1.0);
}
