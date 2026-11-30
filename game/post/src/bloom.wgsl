struct bloom_vertex_out {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) payload: u32,
    @location(1) uv: vec2f,
}
@vertex fn bloom_vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) instance: u32) -> bloom_vertex_out {
    let p = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3))[i];
    return bloom_vertex_out(vec4f(p,1,1), exact_record(instance).payload, p*vec2f(0.5,-0.5)+0.5);
}
@group(2) @binding(2) var bloom_halo: texture_2d<f32>;
@group(2) @binding(6) var bloom_filter: sampler;
fn bloom_parameter(id: u32, slot: u32) -> f32 {
    return mix(post_payloads[id].before[slot].x, post_payloads[id].now[slot].x, exact_globals.phase);
}
fn bloom_bright(c: vec3f, threshold: f32) -> vec3f {
    let peak = max(max(c.r,c.g),c.b);
    return c * smoothstep(threshold, threshold + max(threshold, 0.00001), peak);
}
@fragment fn bloom_extract(v: bloom_vertex_out) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(post_colour));
    let scale = size / floor(size * 0.5);
    let lo = floor(v.position.xy) * scale;
    let hi = lo + scale;
    let threshold = bloom_parameter(v.payload, 0u);
    var sum = vec3f(0);
    // A target larger than half its source reaches past the source: those texels are not read.
    let end = min(vec2i(ceil(hi)), vec2i(size));
    for (var y = i32(lo.y); y < end.y; y++) {
        for (var x = i32(lo.x); x < end.x; x++) {
            let corner = vec2f(f32(x), f32(y));
            let weight = min(hi, corner + 1.0) - max(lo, corner);
            let c = textureLoad(post_colour, vec2i(x,y), 0).rgb;
            sum += bloom_bright(c,threshold) * (weight.x * weight.y);
        }
    }
    return vec4f(sum/(scale.x*scale.y), 1);
}
fn bloom_tent(tex: texture_2d<f32>, uv: vec2f, offset: f32) -> vec3f {
    let d = offset / vec2f(textureDimensions(tex));
    return 0.25 * (textureSampleLevel(tex,bloom_filter,uv+d,0).rgb
        + textureSampleLevel(tex,bloom_filter,uv-d,0).rgb
        + textureSampleLevel(tex,bloom_filter,uv+vec2f(d.x,-d.y),0).rgb
        + textureSampleLevel(tex,bloom_filter,uv+vec2f(-d.x,d.y),0).rgb);
}
@fragment fn bloom_reduce(v: bloom_vertex_out) -> @location(0) vec4f {
    return vec4f(bloom_tent(post_colour, v.uv, 0.5),1);
}
@fragment fn bloom_expand(v: bloom_vertex_out) -> @location(0) vec4f {
    let radius = bloom_parameter(v.payload,2u)*0.01*f32(textureDimensions(post_colour).y);
    return vec4f(bloom_tent(post_colour, v.uv, 0.5/max(1.0,radius)),smoothstep(0.25,1.0,radius));
}
fn bloom_add(input: vec4f, glow: vec3f, id: u32) -> vec4f {
    let c = input.rgb + glow*bloom_parameter(id,1u);
    let flags = post_payloads[id].stepped;
    if (flags.y == flags.z) { return vec4f(c,input.a); }
    let transferred = select(post_srgb_to_linear(c),post_linear_to_srgb(c),flags.z != 0u);
    return vec4f(transferred,input.a);
}
@fragment fn bloom_single(v: bloom_vertex_out) -> @location(0) vec4f {
    let c = textureLoad(post_colour,vec2i(v.position.xy),0);
    return bloom_add(c,bloom_bright(c.rgb,bloom_parameter(v.payload,0u)),v.payload);
}
@fragment fn bloom_compose(v: bloom_vertex_out) -> @location(0) vec4f {
    let c = textureLoad(post_colour,vec2i(v.position.xy),0);
    let radius = bloom_parameter(v.payload,2u)*0.01*f32(textureDimensions(bloom_halo).y);
    let spread = bloom_tent(bloom_halo,v.uv,0.5/max(1.0,radius));
    let local_light = bloom_bright(c.rgb,bloom_parameter(v.payload,0u));
    return bloom_add(c,mix(local_light,spread,clamp(2.0*radius,0.0,1.0)),v.payload);
}
