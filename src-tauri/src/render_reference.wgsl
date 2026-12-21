struct Hit {
    distance: f32,
    normal: vec3<f32>,
    material: vec4<f32>,
    roughness: f32,
    optics: vec4<f32>,
    layer: vec4<f32>,
    layer_roughness: vec3<f32>,
    scattering: vec4<f32>,
    instance: u32,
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
    optics: vec4<f32>,
    layer: vec4<f32>,
    layer_roughness: vec4<f32>,
    scattering: vec4<f32>,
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
    var result = Hit(limit, vec3(0.0), instance.material, bitcast<f32>(instance.span.z), instance.optics, instance.layer, instance.layer_roughness.xyz, instance.scattering, 0u);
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
    var result = Hit(limit, vec3(0.0), vec4(0.0), 0.5, vec4(0.0, 1.0, 0.0, 0.0), vec4(0.0), vec3(0.0), vec4(0.0), 0u);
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
        if candidate.distance < result.distance {
            result = candidate;
            result.instance = node.links.y;
        }
    }
    return result;
}

struct SurfaceResponse {
    diffuse_scale: vec3<f32>,
    reflection: bool,
    exit_cosine: f32,
}

fn base_brdf(surface: Hit, view: vec3<f32>, light: vec3<f32>, material: vec4<f32>, width: f32,
    response: SurfaceResponse,
) -> vec3<f32> {
    let pi = 3.14159265;
    let color = material.rgb;
    let metallic = material.w;
    let diffuse = color * (1.0 - metallic) / pi * response.diffuse_scale;
    if !response.reflection || metallic == 0.0 { return diffuse; }
    let nv = max(0.0, dot(surface.normal, view));
    let nl = max(0.0, dot(surface.normal, light));
    let sum = view + light;
    if nv <= 0.0 || nl <= 0.0 || dot(sum, sum) <= 1e-12 {
        return diffuse;
    }
    let halfway = normalize(sum);
    let nh = clamp(dot(surface.normal, halfway), 0.0, 1.0);
    let vh = clamp(dot(view, halfway), 0.0, 1.0);
    let roughness = max(width, 0.04);
    let alpha = roughness * roughness;
    let alpha2 = alpha * alpha;
    let denominator = (1.0 - nh * nh) + nh * nh * alpha2;
    let distribution = alpha2 / (pi * denominator * denominator);
    let gv = nv + sqrt(alpha2 + (1.0 - alpha2) * nv * nv);
    let gl = nl + sqrt(alpha2 + (1.0 - alpha2) * nl * nl);
    let fresnel = color + (vec3(1.0) - color) * pow(1.0 - vh, 5.0);
    return diffuse + metallic * distribution * fresnel / (gv * gl);
}

fn brdf(surface: Hit, view: vec3<f32>, light: vec3<f32>) -> vec3<f32> {
    return brdf_with(surface, view, light, surface_response(surface, view));
}

fn surface_response(surface: Hit, view: vec3<f32>) -> SurfaceResponse {
    return SurfaceResponse(vec3(1.0), true, clamp(dot(surface.normal, view), 0.0, 1.0));
}

fn brdf_with(surface: Hit, view: vec3<f32>, light: vec3<f32>, response: SurfaceResponse) -> vec3<f32> {
    var result = base_brdf(surface, view, light, surface.material, surface.roughness, response);
    if surface.layer.w == 0.0 && surface.optics.w == 0.0 { return result; }
    let incoming = 1.0 - pow(1.0 - clamp(dot(surface.normal, light), 0.0, 1.0), 5.0);
    let outgoing = 1.0 - pow(1.0 - response.exit_cosine, 5.0);
    // The lower layers lose Fresnel reflection on both crossings.
    for (var i = 0u; i < 2u; i++) {
        let layer = select(surface.layer, vec4(0.04, 0.04, 0.04, surface.optics.w), i == 1u);
        if layer.w == 0.0 { continue; }
        let width = select(surface.layer_roughness.y, surface.layer_roughness.x, i == 1u);
        let reflection = base_brdf(surface, view, light, vec4(layer.rgb, 1.0), width, response);
        let pass_factor = vec3(1.0) - layer.rgb;
        let through = pass_factor * pass_factor * (incoming * outgoing);
        result = result * (vec3(1.0 - layer.w) + layer.w * through) + layer.w * reflection;
    }
    return result;
}

fn shadow_transmission(start: vec3<f32>, direction: vec3<f32>, limit: f32) -> vec3<f32> {
    var origin = start;
    var remaining = limit;
    var throughput = vec3(1.0);
    var inside = false;
    for (var depth = 0u; depth < 12u; depth++) {
        let blocker = hit(origin, direction, remaining);
        if blocker.distance >= remaining { return throughput; }
        if blocker.optics.x == 0.0 { return vec3(0.0); }
        let cosine = clamp(-dot(blocker.normal, direction), 0.0, 1.0);
        let ior = blocker.optics.y;
        let ratio = (ior - 1.0) / (ior + 1.0);
        let transmission = (1.0 - ratio * ratio) * (1.0 - pow(1.0 - cosine, 5.0));
        throughput *= select(transmission, 1.0, ior == 1.0);
        if !inside {
            throughput *= blocker.material.rgb * blocker.optics.x * (1.0 - 0.5 * blocker.optics.z);
        }
        inside = !inside;
        let advance = blocker.distance + 1e-4;
        if advance >= remaining { return throughput; }
        origin += direction * advance;
        remaining -= advance;
    }
    return vec3(0.0);
}

fn environment_contribution(
    surface: Hit, origin: vec3<f32>, view: vec3<f32>, toward: vec3<f32>,
    light_pdf: f32, far: f32, path_seed: u32, response: SurfaceResponse,
) -> vec3<f32> {
    let cosine = max(0.0, dot(surface.normal, toward));
    if cosine == 0.0 {
        return vec3(0.0);
    }
    let weight = cosine / (cosine / 3.14159265 + light_pdf);
    // Both sampling PDFs and the BRDF refer to the initial receiver direction.
    var outgoing = toward;
    var visibility = vec3(1.0);
    if params[5].z > 0.0 {
        var seed = path_seed;
        let path = glass_path(hit(origin, toward, far), origin, toward, &seed);
        if path.surface.distance < far { return vec3(0.0); }
        outgoing = path.ray;
        visibility = path.weight;
    } else {
        visibility = shadow_transmission(origin, toward, far);
    }
    return weight * environment_sample(outgoing) * brdf_with(surface, view, toward, response) * visibility;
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

// Four stratified light rays per sample, with the same cone PDF and
// normalized disk density estimate as RenderScene::caustic.
fn caustic(surface: Hit, position: vec3<f32>, view: vec3<f32>, light: vec3<f32>,
    emitter: vec3<f32>, area: bool, toward: vec3<f32>, distance: f32, random: vec2<f32>, response: SurfaceResponse) -> vec3<f32> {
    var result = vec3(0.0);
    let radius2 = 0.0025 * distance * distance;
    let axis = -toward;
    let bits = bitcast<u32>(random.y);
    var seed = bitcast<u32>(random.x) ^ ((bits << 16u) | (bits >> 16u));
    for (var i = 0u; i < 4u; i++) {
        let uv = vec2((f32(i) + random.x) * 0.04, fract(random.y + f32(i) * 0.618034));
        let initial = cosine_direction(axis, uv);
        let angular = select(0.25, max(dot(emitter, initial), 0.0), area);
        let path = glass_path(hit(light, initial, 1e30), light, initial, &seed);
        if !path.transmitted || path.surface.distance >= 1e30 || dot(surface.normal, path.surface.normal) < 0.95 {
            continue;
        }
        let delta = path.origin + path.ray * path.surface.distance - position;
        let falloff = 1.0 - dot(delta, delta) / radius2;
        if falloff <= 0.0 || abs(dot(delta, surface.normal)) > distance * 0.005 { continue; }
        let scale = 0.08 * angular * falloff / (radius2 * dot(axis, initial));
        result += brdf_with(surface, view, -path.ray, response) * path.weight * scale;
    }
    return result;
}

fn direct_at(
    surface: Hit, position: vec3<f32>, view: vec3<f32>,
    light_random: vec2<f32>, cosine_random: vec2<f32>, environment_random: vec3<f32>, far: f32,
    response: SurfaceResponse,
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
            var emitter = vec3(0.0);
            var angular = 0.25;
            if area {
                emitter = normalize(cross(u, v));
                angular = max(0.0, -dot(emitter, toward));
            }
            let shadow_limit = distance - 1e-5;
            if cosine > 0.0 && angular > 0.0 {
                var visibility = vec3(1.0);
                if params[slot + 2u].w > 0.0 {
                    let focused = caustic(surface, position, view, sample_position, emitter, area, toward, distance, cosine_random, response);
                    let power = light.w / (3.14159265 * params[0].w * params[0].w);
                    add_light(&result, focused * tint.rgb * power, u32(params[slot + 3u].w));
                    if hit(origin, toward, shadow_limit).distance < shadow_limit { continue; }
                } else {
                    visibility = shadow_transmission(origin, toward, shadow_limit);
                }
                let meters = distance * params[0].w;
                let weight = light.w * cosine * angular / (3.14159265 * max(meters * meters, 1e-12));
                add_light(&result, brdf_with(surface, view, toward, response) * tint.rgb * weight * visibility, u32(params[slot + 3u].w));
            }
        }
    }
    if params[4].y > 0.0 && params[4].w > 0.0 {
        let bits = bitcast<u32>(light_random.y);
        let seed = bitcast<u32>(light_random.x) ^ ((bits << 16u) | (bits >> 16u));
        let toward = cosine_direction(surface.normal, cosine_random);
        let size = vec2<u32>(params[4].yz);
        add_light(&result, environment_contribution(surface, origin, view, toward, environment_pdf(toward, size), far, seed, response), u32(params[71].w));
        let sampled = environment_direction(size, environment_random);
        add_light(&result, environment_contribution(surface, origin, view, sampled.xyz, sampled.w, far, seed ^ 0x85ebca6bu, response), u32(params[71].w));
    }
    return result;
}

fn direct(
    surface: Hit, position: vec3<f32>, view: vec3<f32>, light_random: vec2<f32>,
    cosine_random: vec2<f32>, environment_random: vec3<f32>, far: f32, path_seed: u32,
) -> Lighting {
    var response = surface_response(surface, view);
    let strength = surface.scattering.w;
    if strength <= 0.0 || surface.material.w >= 1.0 {
        return direct_at(surface, position, view, light_random, cosine_random, environment_random, far, response);
    }

    // Same normalized disk profile as the CPU. Project back onto this instance.
    var seed = path_seed;
    let disk = 1.0 - sqrt(1.0 - glass_random(&seed));
    let angle = glass_random(&seed);
    let probe = cosine_direction(surface.normal, vec2(disk, angle));
    let tangent = probe - surface.normal * dot(probe, surface.normal);
    let radius = surface.layer_roughness.z;
    let origin = (position + tangent * radius) + surface.normal * radius;
    let hit_limit = 2.0 * radius;
    let entry = hit(origin, -surface.normal, hit_limit);
    var incident_surface = surface;
    var incident_position = position;
    if entry.distance < hit_limit && entry.instance == surface.instance
        && dot(entry.normal, surface.normal) >= 0.5 {
        incident_surface.normal = entry.normal;
        incident_position = origin - surface.normal * entry.distance;
    }

    response.diffuse_scale = vec3(1.0 - strength);
    var local = direct_at(surface, position, view, light_random, cosine_random, environment_random, far, response);
    response.diffuse_scale = surface.scattering.rgb * strength;
    response.reflection = false;
    let scattered = direct_at(incident_surface, incident_position, view, light_random,
        cosine_random, environment_random, far, response);
    local.beauty += scattered.beauty;
    if params[75].w > 0.0 {
        for (var group = 0u; group < 4u; group++) {
            local.groups[group] += scattered.groups[group];
        }
    }
    return local;
}

fn glass_random(seed: ptr<function, u32>) -> f32 {
    *seed += 0x9e3779b9u;
    var x = *seed;
    x = (x ^ (x >> 16u)) * 0x7feb352du;
    x = (x ^ (x >> 15u)) * 0x846ca68bu;
    return f32((x ^ (x >> 16u)) >> 8u) / 16777216.0;
}

struct Path {
    surface: Hit,
    origin: vec3<f32>,
    ray: vec3<f32>,
    weight: vec3<f32>,
    transmitted: bool,
}

fn glass_path(initial: Hit, origin: vec3<f32>, ray: vec3<f32>, seed: ptr<function,u32>) -> Path {
    var path = Path(initial, origin, ray, vec3(1.0), false);
    var inside = false;
    for (var depth = 0u; depth < 12u; depth++) {
        let surface = path.surface;
        if surface.optics.x == 0.0 || (!inside && glass_random(seed) >= surface.optics.x) {
            return path;
        }
        let position = path.origin + path.ray * surface.distance;
        let n = surface.normal;
        let ior = surface.optics.y;
        let eta = select(1.0 / ior, ior, inside);
        let cosine = clamp(-dot(n, path.ray), 0.0, 1.0);
        let k = 1.0 - eta * eta * (1.0 - cosine * cosine);
        let ratio = (ior - 1.0) / (ior + 1.0);
        let r0 = ratio * ratio;
        let grazing = select(cosine, sqrt(max(k, 0.0)), inside);
        let fresnel = select(r0 + (1.0 - r0) * pow(1.0 - grazing, 5.0), 0.0, ior == 1.0);
        if k < 0.0 || glass_random(seed) < fresnel {
            path.ray = normalize(path.ray + 2.0 * cosine * n);
            path.origin = position + n * 1e-4;
        } else {
            path.ray = normalize(eta * path.ray + (eta * cosine - sqrt(k)) * n);
            let frost = surface.optics.z;
            if frost > 0.0 {
                let u = glass_random(seed);
                let v = glass_random(seed);
                let scatter = cosine_direction(-n, vec2(u, v));
                path.ray = normalize(path.ray * (1.0 - frost) + scatter * frost);
            }
            if !inside { path.weight *= surface.material.rgb; }
            path.transmitted = true;
            inside = !inside;
            path.origin = position - n * 1e-4;
        }
        path.surface = hit(path.origin, path.ray, 1e30);
    }
    path.weight = vec3(0.0);
    path.surface.distance = 1e30;
    return path;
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
    let initial = hit(params[0].xyz, direction, far);
    if first && params[75].z > 0.0 {
        surface_guides[index] = vec4(initial.normal, select(-1.0, initial.distance, initial.distance < far));
    }
    let record_aovs = params[75].w > 0.0;
    var seed = bitcast<u32>(params[6].x) ^ (pixel.x * 0x9e3779b9u) ^ (pixel.y * 0x85ebca6bu);
    let path = glass_path(initial, params[0].xyz, direction, &seed);
    let surface = path.surface;
    var result: Lighting;
    if surface.distance >= far {
        add_light(&result, environment_sample(path.ray), u32(params[71].w));
    } else {
        let position = path.origin + surface.distance * path.ray;
        result = direct(surface, position, -path.ray, params[5].xy, params[71].yz, params[72].xyz, far, seed);
        if params[72].w > 0.0 {
            let bounce = cosine_direction(surface.normal, params[73].xy);
            let origin = position + surface.normal * 1e-5;
            let obstacle = hit(origin, bounce, far);
            let next = glass_path(obstacle, origin, bounce, &seed);
            let secondary = next.surface;
            // Environment MIS includes transmitted visibility.
            if secondary.distance < far {
                let secondary_position = next.origin + secondary.distance * next.ray;
                let incoming = direct(
                    secondary, secondary_position, -next.ray,
                    params[73].zw, params[74].xy, vec3(params[74].zw, params[75].x), far, seed ^ 0x85ebca6bu,
                );
                let response = next.weight * 3.14159265 * brdf(surface, -path.ray, bounce);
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
            aovs[index].albedo = vec4(select(vec3(0.0), initial.material.rgb, initial.distance < far), 1.0);
        }
        for (var group = 0u; group < 4u; group += 1u) {
            let value = vec4(path.weight * result.groups[group], 0.0);
            if first { aovs[index].groups[group] = value; }
            else { aovs[index].groups[group] += value; }
        }
    }
    let rgb = path.weight * result.beauty;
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
