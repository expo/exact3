@vertex
fn depth_probe_vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let points = array(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.));
    return vec4f(points[i], 0., 1.);
}

@fragment
fn depth_probe_fragment() -> @location(0) vec4f {
    return vec4f(0., 1., 0., 1.);
}
