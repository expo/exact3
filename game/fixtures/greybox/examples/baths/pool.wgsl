// The scene contains a second, vertically mirrored instance of each structure.
// The reversed perspective depth tells us which samples passed through y = 0.
fn sight(m: mat4x4f, uv: vec2f) -> vec3f {
    let dx = m[0].xyz;
    let dy = m[1].xyz;
    return m[3].xyz + (2.0 * uv.x - 1.0) * dx / dot(dx, dx) + (1.0 - 2.0 * uv.y) * dy / dot(dy, dy);
}

fn grain(q: vec2f) -> f32 {
    let a = fract(vec3f(q.xyx) * vec3f(0.1031, 0.1030, 0.0973));
    let b = a + dot(a, a.yzx + 33.33);
    return fract((b.x + b.y) * b.z);
}

fn haze(q: vec2f) -> f32 {
    let t = smoothstep(vec2f(0.0), vec2f(1.0), fract(q));
    let i = floor(q);
    let a = mix(grain(i), grain(i + vec2f(1, 0)), t.x);
    let b = mix(grain(i + vec2f(0, 1)), grain(i + vec2f(1, 1)), t.x);
    return mix(a, b, t.y);
}

fn coast(ray: vec3f, eye: vec3f, sun: vec3f, sunlight: f32) -> vec3f {
    let uv = ray.xy / max(0.35, abs(ray.z));
    let cloud = haze(uv * vec2f(5.0, 19.0)) * 0.55 + haze(uv * vec2f(12, 49)) * 0.27 + haze(uv * vec2f(24, 103)) * 0.18;
    let d = distance(ray, sun);
    let dusk = vec3f(1.0, 0.54, 0.23);
    var sky = mix(vec3f(12400, 5800, 2800), vec3f(1560, 3290, 5400), smoothstep(-0.03, 0.31, ray.y));
    sky = sky * (0.40 + cloud * 1.12) + sunlight * dusk * 21000.0 * exp(-d * 10.0);
    sky += sunlight * vec3f(1.0, 0.87, 0.61) * (43000.0 * exp(-d * 49.0) + 39000.0 * (1.0 - smoothstep(0.009, 0.012, d)));
    let headland = 0.095 * exp(-abs(uv.x + 0.14)*4.4) + 0.079 * exp(-abs(uv.x + 1.29)*4.0);
    let shore = headland + 0.037 * haze(uv * vec2f(22, 11)) + 0.014 * haze(uv * vec2f(121, 72)) - 0.076;
    if (ray.y < shore && ray.y > -0.036 - headland*0.58) {
        sky = mix(vec3f(1500, 1160, 820), vec3f(270, 365, 435), smoothstep(0.0, 0.08, headland)) * (0.44 + cloud * 0.40 + 0.73*haze(uv * vec2f(77, 43)));
    } else if (ray.y < 0.0) {
        let sea = haze(uv * vec2f(50, 490));
        sky = vec3f(1250, 1690, 2320) * (0.55 + sea * 0.68) + sunlight * dusk * 6300.0 * exp(-abs(ray.x - sun.x)*6.0)*sea;
    }
    // Small transmission differences across the individual panes.
    let pane = eye + ray * ((sign(ray.z)*14.0 - eye.z) * sign(ray.z) / max(0.05, abs(ray.z)));
    let glass = grain(floor((pane.xy - vec2f(0, 1.3)) / vec2f(0.62, 0.8)));
    return sky * (0.395 + 0.21 * glass);
}

// Test each texel against the water plane before interpolation. Dry taps
// fall back to the undisplaced reflection, never the foreground railing.
fn wet_tap(at: vec2i, size: vec2f, m: mat4x4f, eye: vec3f, fallback: vec4f) -> vec4f {
    let coord = clamp(at, vec2i(0), vec2i(size) - vec2i(1));
    let ray = sight(m, (vec2f(coord) + 0.5) / size);
    let z = textureLoad(post_depth, coord, 0);
    let wall = (14.4 - sign(ray.z)*eye.z) / max(0.01,abs(ray.z));
    let wet = eye.y + ray.y * min(0.1 / max(z,0.00001), wall) < 0.0;
    return select(fallback, textureLoad(post_colour, coord, 0), wet);
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f,8>) -> vec4f {
    let m = transpose(exact_globals.view_proj);
    let eye = p[0].xyz;
    let sun = normalize(p[1].xyz);
    let t = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / 60.0;
    let dir = sight(m, point);
    let ray = normalize(dir);
    let hit = 0.1 / max(depth.x, 0.00001);
    let slide_x = p[4].x;
    let splash = p[5].x;
    let sunlight = p[6].x;
    let sun_gap = distance(ray, sun);
    let warm = vec3f(1.0, 0.56, 0.245);
    let wall_dist = (14.4 - sign(dir.z)*eye.z) / max(0.01,abs(dir.z));
    if (eye.y + dir.y * min(hit, wall_dist) >= 0.0) {
        var wall = colour.rgb;
        if (colour.a < 1.0) {
            wall += coast(ray, eye, sun, sunlight) * (1.0 - colour.a);
        }
        // A film of running water on the upper surface of the slide.
        let pos = eye + dir * hit;
        let dx = abs(pos.x - slide_x);
        // The film keeps to the flume's centre line, so the deck edge and
        // visitors inside the same box stay dry. As in trip.rs, the line runs
        // straight from the crest to curve(SLOPE), then on a 1.92 m arc to
        // RUNOUT.
        let arc = 2.55 - min(pos.z, 2.55);
        let run = mix(5.64, 0.792, (pos.z + 3.18) / 4.23);
        let bend = 1.99 - sqrt(max(1.92 * 1.92 - arc * arc, 0.0));
        let above = pos.y - select(bend, run, pos.z < 1.05);
        if (dx < 0.628 && pos.z > -3.18 && pos.z < 2.55 && pos.y > 0.11 && above > -0.05 && above < 0.3) {
            let stream = vec2f(pos.x, pos.z - pos.y - 2.95*t);
            let line = haze(stream * vec2f(31, 0.7)) + 0.5*haze(stream * vec2f(54, 2.0));
            let stripe = smoothstep(0.65, 1.45, line);
            wall += vec3f(302, 347, 374) * (0.16 + stripe*0.79);
            wall += sunlight * warm * 1560.0 * smoothstep(0.39,0.63,dx) * stripe;
        }
        let glow = sunlight * warm * (1850.0 * exp(-sun_gap * 11.0) + 7600.0 * exp(-sun_gap * 36.0));
        let air = vec3f(575, 421, 315) * (1.0 - exp(-0.005 * min(hit, 40.0)));
        // The veil of light at the windows falls away on surfaces inside
        // the hall. A partly covered sample still shows the sky behind it.
        let veil = smoothstep(0.85, 0.99, hit / wall_dist);
        return vec4f(wall + glow * mix(1.0, veil, colour.a) + air, 1.0);
    }
    let surface = eye + dir * (-eye.y / dir.y);

    let base = surface.xz;
    let broad = haze(base * 0.81 + vec2f(0.20, -0.27)*t);
    let crest = haze(base*vec2f(1.16, 3.3) + vec2f(-0.31, 0.8)*t + broad * 0.99);
    let small = haze(base*vec2f(3.1, 7.3) + vec2f(0.6, -0.9)*t + crest * 0.65);
    let detail = haze(base*vec2f(6, 12) - vec2f(1.6, 3.1)*t);
    let wave = vec2f(broad + 0.41*small - 0.705, crest + 0.32*small + 0.08*detail - 0.7);
    let displaced = clamp(point + p[2].x * vec2f(0.019,0.055)*wave*smoothstep(0.02,0.34,-ray.y), vec2f(0), vec2f(0.9999));
    let sample_at = displaced * size - 0.5;
    let px = vec2i(floor(sample_at));
    let f = fract(sample_at);
    let a = wet_tap(px, size, m, eye, colour);
    let b = wet_tap(px + vec2i(1,0), size, m, eye, colour);
    let c = wet_tap(px + vec2i(0,1), size, m, eye, colour);
    let d = wet_tap(px + vec2i(1,1), size, m, eye, colour);
    let scene = mix(mix(a,b,f.x), mix(c,d,f.x), f.y);
    let reflected = normalize(sight(m, displaced)) * vec3f(1,-1,1);
    var image = scene.rgb;
    if (scene.a < 1.0) {
        image += coast(reflected, eye * vec3f(1,-1,1), sun, sunlight) * (1.0 - scene.a);
    }
    let fresnel = 0.135 + 0.70*pow(1.0 - abs(ray.y),5.0);
    let agitation = smoothstep(0.0, 0.8, p[2].x);
    let tint = mix(0.91, 0.68 + 0.31 * crest + 0.15 * detail, agitation);
    let teal = vec3f(67, 185, 157) * tint;
    let glitter = sunlight * 8600.0 * exp(-24.0 * distance(reflected,sun)) * mix(1.0, 0.7 + 0.6*detail, agitation);
    let outflow = length((base - vec2f(slide_x,2.65))*vec2f(0.8, 1.0));
    let foam = max(0.0,1.0-outflow*1.36) * smoothstep(0.32,0.84,detail + 0.17*small);
    let distance_to_impact = length(base - vec2f(slide_x, 3.15));
    let ring = 1.0 - smoothstep(0.0, 0.52, abs(distance_to_impact - splash * 3.75));
    let spray = select(0.0, (1.0-smoothstep(0.25,1.55,splash)) * ring * (0.4+detail), splash >= 0.0);
    let water = teal + vec3f(2300,3300,3510)*spray + foam * vec3f(910,1200,1310) * p[2].x + p[3].x * (min(image,vec3f(19500))*vec3f(0.72,0.88,0.91)*fresnel + glitter*warm);
    return vec4f(water,1.0);
}
