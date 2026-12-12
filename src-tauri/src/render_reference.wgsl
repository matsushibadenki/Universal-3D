struct Hit {
    distance: f32,
    normal: vec3<f32>,
    material: vec4<f32>,
    roughness: f32,
}

struct Node {
    minimum: vec4<f32>,
    maximum: vec4<f32>,
    links: vec4<u32>,
}

struct Triangle {
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
}

struct Instance {
    inverse: array<vec4<f32>, 3>,
    material: vec4<f32>,
    span: vec4<u32>,
}

@group(0) @binding(0) var<storage, read> triangles: array<Triangle>;
@group(0) @binding(1) var<uniform> params: array<vec4<f32>, 77>;
@group(0) @binding(2) var<storage, read_write> output: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> nodes: array<Node>;
@group(0) @binding(4) var<storage, read> instances: array<Instance>;
@group(0) @binding(5) var<storage, read> environment: array<vec4<f32>>;
// RGB Welford M2 and the convergence streak. Alpha=2 freezes the pixel.
@group(0) @binding(6) var<storage, read_write> statistics: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read_write> surface_guides: array<vec4<f32>>;

struct AovPixel {
    albedo: vec4<f32>,
    groups: array<vec4<f32>, 4>,
}

@group(0) @binding(8) var<storage, read_write> aovs: array<AovPixel>;

struct Lighting {
    beauty: vec3<f32>,
    groups: array<vec3<f32>, 4>,
}

fn add_light(result: ptr<function, Lighting>, contribution: vec3<f32>, group: u32) {
    (*result).beauty += contribution;
    if params[75].w > 0.0 {
        (*result).groups[group] += contribution;
    }
}

fn environment_texel(x: i32, y: i32, width: i32, height: i32) -> vec3<f32> {
    let column = (x + width) % width;
    let row = clamp(y, 0, height - 1);
    return environment[u32(row * width + column)].rgb;
}

fn environment_uv(direction: vec3<f32>) -> vec2<f32> {
    var azimuth = 0.0;
    if direction.x != 0.0 || direction.z != 0.0 {
        azimuth = atan2(direction.z, direction.x);
    }
    return vec2(
        fract(azimuth / 6.28318531 + 0.5 + params[71].x),
        acos(clamp(direction.y, -1.0, 1.0)) / 3.14159265,
    );
}

fn environment_sample(direction: vec3<f32>) -> vec3<f32> {
    let width = i32(params[4].y);
    let height = i32(params[4].z);
    if width == 0 || params[4].w == 0.0 { return vec3(0.0); }
    let uv = environment_uv(direction);
    let position = uv * vec2(f32(width), f32(height)) - vec2(0.5);
    let base = vec2<i32>(floor(position));
    let fraction = fract(position);
    let a = environment_texel(base.x, base.y, width, height);
    let b = environment_texel(base.x + 1, base.y, width, height);
    let c = environment_texel(base.x, base.y + 1, width, height);
    let d = environment_texel(base.x + 1, base.y + 1, width, height);
    return mix(mix(a, b, fraction.x), mix(c, d, fraction.x), fraction.y) * params[4].w;
}

fn environment_texel_pdf(index: u32, size: vec2<u32>) -> f32 {
    var previous = 0.0;
    if index > 0u { previous = environment[index - 1u].w; }
    let mass = environment[index].w - previous;
    let delta = 3.14159265 / f32(size.y);
    let row = f32(index / size.x);
    let area = (6.28318531 / f32(size.x)) * 2.0 * sin((row + 0.5) * delta) * sin(0.5 * delta);
    return mass / area;
}

fn environment_pdf(direction: vec3<f32>, size: vec2<u32>) -> f32 {
    let texel = min(vec2<u32>(environment_uv(direction) * vec2<f32>(size)), size - vec2(1u));
    return environment_texel_pdf(texel.y * size.x + texel.x, size);
}

fn environment_direction(size: vec2<u32>, random: vec3<f32>) -> vec4<f32> {
    var low = 0u;
    var high = size.x * size.y;
    while low < high {
        let middle = low + (high - low) / 2u;
        if environment[middle].w <= random.x {
            low = middle + 1u;
        } else {
            high = middle;
        }
    }
    let index = low;
    let row = index / size.x;
    let column = index % size.x;
    let north = cos(3.14159265 * f32(row) / f32(size.y));
    let south = cos(3.14159265 * f32(row + 1u) / f32(size.y));
    let y = north + (south - north) * random.z;
    let phi = 6.28318531 * ((f32(column) + random.y) / f32(size.x) - 0.5 - params[71].x);
    let radius = sqrt(max(0.0, 1.0 - y * y));
    return vec4(radius * cos(phi), y, radius * sin(phi), environment_texel_pdf(index, size));
}

fn intersects(node: Node, origin: vec3<f32>, direction: vec3<f32>, limit: f32) -> bool {
    var low = 0.0;
    var high = limit;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let margin = 1e-6 * max(1.0, max(abs(node.minimum[axis]), abs(node.maximum[axis])));
        let a = node.minimum[axis] - margin - origin[axis];
        let b = node.maximum[axis] + margin - origin[axis];
        let ray = direction[axis];
        if ray == 0.0 {
            if a > 0.0 || b < 0.0 { return false; }
        } else {
            let first = a / ray;
            let last = b / ray;
            low = max(low, min(first, last));
            high = min(high, max(first, last));
            if high < low { return false; }
        }
    }
    return true;
}

fn hit_instance(origin: vec3<f32>, direction: vec3<f32>, instance: Instance, limit: f32) -> Hit {
    let o = vec4(origin, 1.0);
    let d = vec4(direction, 0.0);
    let r0 = instance.inverse[0];
    let r1 = instance.inverse[1];
    let r2 = instance.inverse[2];
    let local_origin = vec3(dot(r0, o), dot(r1, o), dot(r2, o));
    // Preserve the world-space ray parameter under nonuniform scaling.
    let local_direction = vec3(dot(r0, d), dot(r1, d), dot(r2, d));
    var result = Hit(limit, vec3(0.0), instance.material, bitcast<f32>(instance.span.z));
    var cursor = instance.span.x;
    while cursor < instance.span.y {
        let node = nodes[cursor];
        if !intersects(node, local_origin, local_direction, result.distance) {
            cursor = node.links.x;
            continue;
        }
        cursor += 1u;
        if node.links.z == 0u { continue; }
        let triangle = triangles[node.links.y];
        let a = triangle.a.xyz;
        let ab = triangle.b.xyz - a;
        let ac = triangle.c.xyz - a;
        let p = cross(local_direction, ac);
        let det = dot(ab, p);
        if abs(det) <= 1e-8 { continue; }
        let offset = local_origin - a;
        let u = dot(offset, p) / det;
        let q = cross(offset, ab);
        let v = dot(local_direction, q) / det;
        if u < 0.0 || v < 0.0 || u + v > 1.0 { continue; }
        let distance = dot(ac, q) / det;
        if distance > 1e-5 && distance < result.distance {
            let n = cross(ab, ac);
            let normal = normalize(n.x * r0.xyz + n.y * r1.xyz + n.z * r2.xyz);
            result.distance = distance;
            result.normal = select(normal, -normal, dot(normal, direction) > 0.0);
        }
    }
    return result;
}

fn hit(origin: vec3<f32>, direction: vec3<f32>, limit: f32) -> Hit {
    var result = Hit(limit, vec3(0.0), vec4(0.0), 0.5);
    var cursor = 0u;
    while cursor < u32(params[6].z) {
        let node = nodes[cursor];
        if !intersects(node, origin, direction, result.distance) {
            cursor = node.links.x;
            continue;
        }
        cursor += 1u;
        if node.links.z == 0u { continue; }
        let candidate = hit_instance(origin, direction, instances[node.links.y], result.distance);
        if candidate.distance < result.distance { result = candidate; }
    }
    return result;
}

fn brdf(surface: Hit, view: vec3<f32>, light: vec3<f32>) -> vec3<f32> {
    let pi = 3.14159265;
    let color = surface.material.rgb;
    let metallic = surface.material.w;
    let diffuse = color * (1.0 - metallic) / pi;
    let nv = max(0.0, dot(surface.normal, view));
    let nl = max(0.0, dot(surface.normal, light));
    let sum = view + light;
    if metallic == 0.0 || nv <= 0.0 || nl <= 0.0 || dot(sum, sum) <= 1e-12 {
        return diffuse;
    }
    let halfway = normalize(sum);
    let nh = clamp(dot(surface.normal, halfway), 0.0, 1.0);
    let vh = clamp(dot(view, halfway), 0.0, 1.0);
    let roughness = max(surface.roughness, 0.04);
    let alpha = roughness * roughness;
    let alpha2 = alpha * alpha;
    let denominator = (1.0 - nh * nh) + nh * nh * alpha2;
    let distribution = alpha2 / (pi * denominator * denominator);
    let gv = nv + sqrt(alpha2 + (1.0 - alpha2) * nv * nv);
    let gl = nl + sqrt(alpha2 + (1.0 - alpha2) * nl * nl);
    let fresnel = color + (vec3(1.0) - color) * pow(1.0 - vh, 5.0);
    return diffuse + metallic * distribution * fresnel / (gv * gl);
}

fn environment_contribution(
    surface: Hit, origin: vec3<f32>, view: vec3<f32>, toward: vec3<f32>,
    light_pdf: f32, far: f32,
) -> vec3<f32> {
    let cosine = max(0.0, dot(surface.normal, toward));
    if cosine == 0.0 || hit(origin, toward, far).distance < far {
        return vec3(0.0);
    }
    let weight = cosine / (cosine / 3.14159265 + light_pdf);
    return weight * environment_sample(toward) * brdf(surface, view, toward);
}

fn cosine_direction(normal: vec3<f32>, random: vec2<f32>) -> vec3<f32> {
    let helper = select(vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), abs(normal.y) < 0.999);
    let tangent = normalize(cross(helper, normal));
    let bitangent = cross(normal, tangent);
    let radius = sqrt(random.x);
    let phi = 6.28318531 * random.y;
    return normalize(radius * (cos(phi) * tangent + sin(phi) * bitangent)
        + sqrt(1.0 - random.x) * normal);
}

fn direct(
    surface: Hit, position: vec3<f32>, view: vec3<f32>,
    light_random: vec2<f32>, cosine_random: vec2<f32>, environment_random: vec3<f32>, far: f32,
) -> Lighting {
    let origin = position + surface.normal * 1e-5;
    var result: Lighting;
    for (var i = 0u; i < u32(params[4].x); i += 1u) {
        let slot = 7u + i * 4u;
        let light = params[slot];
        let tint = params[slot + 1u];
        let u = params[slot + 2u].xyz;
        let v = params[slot + 3u].xyz;
        let area = tint.w != 0.0;
        let sample_position = light.xyz + (light_random.x - 0.5) * u + (light_random.y - 0.5) * v;
        let delta = sample_position - position;
        let distance = length(delta);
        if distance > 1e-5 {
            let toward = delta / distance;
            let cosine = max(0.0, dot(surface.normal, toward));
            var angular = 0.25;
            if area {
                angular = max(0.0, -dot(normalize(cross(u, v)), toward));
            }
            let shadow_limit = distance - 1e-5;
            if cosine > 0.0 && angular > 0.0 && hit(origin, toward, shadow_limit).distance == shadow_limit {
                let meters = distance * params[0].w;
                let weight = light.w * cosine * angular / (3.14159265 * max(meters * meters, 1e-12));
                add_light(&result, brdf(surface, view, toward) * tint.rgb * weight, u32(params[slot + 3u].w));
            }
        }
    }
    if params[4].y > 0.0 && params[4].w > 0.0 {
        let toward = cosine_direction(surface.normal, cosine_random);
        let size = vec2<u32>(params[4].yz);
        add_light(&result, environment_contribution(surface, origin, view, toward, environment_pdf(toward, size), far), u32(params[71].w));
        let sampled = environment_direction(size, environment_random);
        add_light(&result, environment_contribution(surface, origin, view, sampled.xyz, sampled.w, far), u32(params[71].w));
    }
    return result;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = u32(params[2].w);
    let height = u32(params[3].w);
    let region = vec4<u32>(params[76]);
    if id.x >= region.z || id.y >= region.w { return; }
    let pixel = id.xy + region.xy;
    let index = pixel.y * width + pixel.x;
    let adaptive = params[75].y > 0.0;
    let first = params[6].w == 0.0;
    if adaptive && !first && statistics[index].w >= 2.0 {
        return;
    }
    let x = (2.0 * (f32(pixel.x) + params[6].x) / f32(width) - 1.0) * params[1].w * f32(width) / f32(height);
    let y = (1.0 - 2.0 * (f32(pixel.y) + params[6].y) / f32(height)) * params[1].w;
    let direction = normalize(params[1].xyz + x * params[2].xyz + y * params[3].xyz);
    let far = 1e30;
    let surface = hit(params[0].xyz, direction, far);
    if first && params[75].z > 0.0 {
        surface_guides[index] = vec4(surface.normal, select(-1.0, surface.distance, surface.distance < far));
    }
    let record_aovs = params[75].w > 0.0;
    var result: Lighting;
    if surface.distance >= far {
        add_light(&result, environment_sample(direction), u32(params[71].w));
    } else {
        let position = params[0].xyz + surface.distance * direction;
        result = direct(surface, position, -direction, params[5].xy, params[71].yz, params[72].xyz, far);
        if params[72].w > 0.0 {
            let bounce = cosine_direction(surface.normal, params[73].xy);
            let origin = position + surface.normal * 1e-5;
            let secondary = hit(origin, bounce, far);
            // Escape is covered by primary environment MIS. Only surface hits add a bounce.
            if secondary.distance < far {
                let secondary_position = origin + secondary.distance * bounce;
                let incoming = direct(
                    secondary, secondary_position, -bounce,
                    params[73].zw, params[74].xy, vec3(params[74].zw, params[75].x), far,
                );
                let response = 3.14159265 * brdf(surface, -direction, bounce);
                result.beauty += response * incoming.beauty;
                if record_aovs {
                    for (var group = 0u; group < 4u; group += 1u) {
                        result.groups[group] += response * incoming.groups[group];
                    }
                }
            }
        }
    }
    if record_aovs {
        if first {
            aovs[index].albedo = vec4(select(vec3(0.0), surface.material.rgb, surface.distance < far), 1.0);
        }
        for (var group = 0u; group < 4u; group += 1u) {
            let value = vec4(result.groups[group], 0.0);
            if first { aovs[index].groups[group] = value; }
            else { aovs[index].groups[group] += value; }
        }
    }
    let rgb = result.beauty;
    if first {
        output[index] = vec4(rgb, 1.0);
        if adaptive || record_aovs { statistics[index] = vec4(0.0); }
        return;
    }
    let previous = output[index];
    let updated = previous + vec4(rgb, 1.0);
    output[index] = updated;
    if adaptive || record_aovs {
        let count = updated.a;
        let mean = updated.rgb / count;
        let delta = rgb - previous.rgb / previous.a;
        var stats = statistics[index];
        stats = vec4(max(stats.rgb + delta * (rgb - mean), vec3(0.0)), stats.w);
        if adaptive && count >= 16.0 && u32(count) % 8u == 0u {
            let stderr = sqrt(stats.rgb / ((count - 1.0) * count));
            let threshold = vec3(0.002) + 0.04 * abs(mean);
            stats.w = select(0.0, stats.w + 1.0, all(stderr <= threshold));
        }
        statistics[index] = stats;
    }
}
