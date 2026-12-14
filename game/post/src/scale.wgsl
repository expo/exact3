@group(1) @binding(1) var scene_filter: sampler;
@group(2) @binding(0) var scene: texture_2d<f32>;

@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let triangle = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
    return vec4f(triangle[i], 1, 1);
}

@fragment fn upscale(@builtin(position) at: vec4f) -> @location(0) vec4f {
    return textureSampleLevel(scene, scene_filter, at.xy / exact_globals.viewport, 0.);
}
