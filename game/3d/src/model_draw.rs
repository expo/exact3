//! Model registration and drawing through the lit producer's existing passes.

use super::*;
use exact_game_core::data::{self, decimal, Replaced};
use exact_game_render_core::Blend;

pub(super) fn register(a: &mut Attached<()>, solids: &mut Solids, r: &mut Registrar<'_>) {
    r.look::<ModelLook>();
    // A move can turn an owner's handedness, and with it the winding it is drawn in.
    r.poses();
    a.faults = solids.faults;
    solids.light = Some(r.payload_record(&[0; PAYLOAD]));
    let mut s = a.assets.0.borrow_mut();
    assert!(
        !s.registered,
        "M-owner: give a catalogue to one lit producer"
    );
    s.registered = true;
    let pools = [
        s.layers.iter().any(|n| *n > 0),
        s.layers[0] > 0,
        s.layers[1] > 0,
        s.layers[2] > 0,
    ];
    r.shader_part(2, &pools.map(u32::from));
    let placeholder = encode(&Material::new([1.0, 0.0, 1.0]));
    assert_eq!(r.payload_record(&placeholder).index(), 1);
    for model in &mut s.models {
        model.geometry =
            Some(r.geometry_capacity(&LAYOUT, model.entry.size[0], model.entry.size[1] * 2));
        model.payloads = model
            .kinds
            .iter()
            .map(|_| r.payload_record(&placeholder))
            .collect();
    }
    let cube = Shape::cuboid(Vec3::splat(0.5));
    let mut vertices = Vec::new();
    cube.bytes(&mut vertices);
    let vertices = vertices
        .chunks_exact(28)
        .flat_map(|v| v.iter().copied().chain([0; 8]))
        .collect();
    let mut indices = cube.indices.clone();
    indices.extend(
        cube.indices
            .chunks_exact(3)
            .flat_map(|t| [t[0], t[2], t[1]]),
    );
    a.placeholder = Some(r.geometry(&LAYOUT, vertices, Some(indices)));
    for (pool, &layers) in s.layers.iter().enumerate().filter(|(_, n)| **n != 0) {
        let size = 256u32 << (pool % 3);
        let levels = size.trailing_zeros() + 1;
        let length = ((u64::from(size) * u64::from(size) * 4 - 1) / 3 * 4) as usize;
        a.pixels[pool] = (0..layers).map(|_| vec![0; length]).collect();
        r.mip_array(
            pool as u32 + 2,
            POOLS[pool],
            [size; 2],
            layers,
            if pool < 3 {
                Format::Rgba8UnormSrgb
            } else {
                Format::Rgba8Unorm
            },
            levels,
        );
    }
    if s.layers.iter().any(|n| *n > 0) {
        r.sampler_address(8, Filter::Linear, AddressMode::Repeat, Filter::Linear);
        r.sampler_address(9, Filter::Linear, AddressMode::ClampToEdge, Filter::Linear);
    }
    let model = |mut p: Pipeline| {
        p.vertex = "model_vertex".into();
        p.layout = LAYOUT.to_vec();
        p
    };
    for kind in 0..4 {
        a.pipelines.push(r.pipeline(model(
            solids.colour(kind, ["lit_opaque", "lit_cutout"][kind / 2]),
        )));
    }
    for kind in 0..4 {
        a.pipelines.push(r.pipeline(model(solids.depth(kind))));
    }
    a.at = [[0, 4, 0]; 2];
    if let Some((shadows, parts)) = solids.shadows {
        a.at[1] = [a.pipelines.len(), a.pipelines.len() + 4, 0];
        for kind in 0..4 {
            a.pipelines.push(r.pipeline((parts.read)(
                model(solids.colour(kind, ["lit_opaque_sun", "lit_cutout_sun"][kind / 2])),
                &shadows,
            )));
        }
        for kind in 0..4 {
            a.pipelines.push(
                r.pipeline(
                    model(solids.depth(kind))
                        .depth_bias(crate::cascade::BIAS.0, crate::cascade::BIAS.1),
                ),
            );
        }
    }
    for (sun, entry) in ["lit_blended", "lit_blended_sun"].into_iter().enumerate() {
        if sun == 1 && solids.shadows.is_none() {
            break;
        }
        a.at[sun][2] = a.pipelines.len();
        for kind in 4..6 {
            let mut p = model(solids.colour(kind, entry))
                .blend(Blend::Alpha)
                .depth_write(false)
                .back_to_front();
            if sun == 1 {
                let (shadows, parts) = solids.shadows.expect("shadows");
                p = (parts.read)(p, &shadows);
            }
            a.pipelines.push(r.pipeline(p));
        }
    }
    for sun in 0..=usize::from(solids.shadows.is_some()) {
        let mut colour = model(solids.colour(0, ["lit_opaque", "lit_opaque_sun"][sun]));
        let mut depth = model(solids.depth(0));
        if sun == 1 {
            let (shadows, parts) = solids.shadows.expect("shadows");
            colour = (parts.read)(colour, &shadows);
            depth = depth.depth_bias(crate::cascade::BIAS.0, crate::cascade::BIAS.1);
        }
        for mut p in [colour, depth] {
            p.vertex = "model_missing_vertex".into();
            a.missing.push(r.pipeline(p));
        }
    }
}

pub(super) fn draw(
    a: &Attached<()>,
    solids: &Solids,
    role: Role,
    pass: &mut Pass<'_>,
    at: [usize; 2],
) {
    let ([sun, lit], colour) = (at, role == Role::Color);
    let s = a.assets.0.borrow();
    let (every, mut given) = (a.seeded(SolidsFault::EmptyBatches), 0);
    for (i, m) in s.models.iter().enumerate() {
        // Owners whose stand-in was written draw it until the model has arrived.
        if !m.ready || a.seeded(SolidsFault::StandInKept) {
            let key = STAND << 56 | (i as u64) << 40;
            given += solids.batches((role, &mut *pass), at, key, m.stands.iter().map(|e| e.0));
        }
        // And their parts once it has: the placeholder is drawn of the others.
        let stood = m.ready && !a.seeded(SolidsFault::StoodUndrawn)
            || a.seeded(SolidsFault::PlaceholderUnderStandIn);
        for (part, &kind) in m.kinds.iter().enumerate() {
            if !m.ready && part != 0 {
                continue;
            }
            let kind = if m.ready { kind } else { 0 };
            if !colour && kind >= 4 {
                continue;
            }
            let pipeline = if !m.ready {
                a.missing[if colour { lit * 2 } else { sun * 2 + 1 }]
            } else {
                match (colour, kind >= 4) {
                    (true, false) => a.pipelines[a.at[lit][0] + kind],
                    (true, true) => a.pipelines[a.at[lit][2] + kind - 4],
                    (false, _) => a.pipelines[a.at[sun][1] + kind],
                }
            };
            // A class and winding no owner draws the model in is not submitted.
            for (w, mirrored) in [0, MIRRORED].into_iter().enumerate() {
                let (geometry, start, count, base) = if m.ready {
                    let p = m.parts[part];
                    (
                        m.geometry.expect("registered"),
                        p.indices[0] + if mirrored == 0 { 0 } else { m.entry.size[1] },
                        p.indices[1],
                        p.vertices[0] as i32,
                    )
                } else {
                    (
                        a.placeholder.expect("registered"),
                        if mirrored == 0 { 0 } else { 36 },
                        36,
                        0,
                    )
                };
                for (c, class) in [CLASS, CLASS | STOOD].into_iter().enumerate() {
                    if !every && (m.drawn[c][w] == 0 || c == 1 && !stood) {
                        continue;
                    }
                    let first = (class | mirrored) << 56 | u64::from(m.first + part as u32) << 32;
                    pass.draw(
                        Batch::new(pipeline, geometry)
                            .range(start, count)
                            .base_vertex(base)
                            .keys(first..first + (1 << 32)),
                    );
                    given += 1;
                }
            }
        }
    }
    if cfg!(debug_assertions) {
        s.work[0].set(s.work[0].get() + given);
    }
}

pub(super) fn text(a: &Attached<()>, text: &mut String) {
    let vertex = text[exact_game_core::data::find(text, "@vertex\nfn lit_vertex").expect("vertex")
        ..exact_game_core::data::find(text, "\nfn lit_det").expect("vertex end")]
        .to_owned();
    let vertex = vertex.replaced("lit_vertex", "model_vertex").replaced("@builtin(instance_index)", "@location(3) uv: vec2f, @builtin(instance_index)").replaced("out.material = record.payload;", "out.material = record.word0;\n    out.over = select(0u, record.payload, (record.word1 & 0x80000000u) != 0u);\n    out.uv = uv;");
    *text = text.replaced("@location(3) @interpolate(flat) material: u32,", "@location(3) @interpolate(flat) material: u32,\n    @location(4) uv: vec2f,\n    @location(5) @interpolate(flat) over: u32,");
    *text = text
        .replaced(
            "let m = lit_payloads[in.material].v;",
            "let m = model_material(in);",
        )
        .replaced(
            "let base = m[0].rgb * in.colour.rgb;",
            "let base = m[0].rgb * in.colour.rgb * model_picture(in).rgb;",
        )
        .replaced(
            "lit_payloads[in.material].v[0].a",
            "model_material(in)[0].a * model_picture(in).a",
        );
    text.push_str(&vertex);
    text.push_str(
        &vertex
            .replaced("model_vertex", "model_missing_vertex")
            .replaced("out.material = record.word0;", "out.material = 1u;")
            .replaced(
                "out.over = select(0u, record.payload, (record.word1 & 0x80000000u) != 0u);",
                "out.over = 0u;",
            ),
    );
    text.push_str(crate::text::shader!("model.wgsl"));
    let s = a.assets.0.borrow();
    if s.layers.iter().any(|n| *n > 0) {
        text.push_str(crate::text::shader!("model_sampling.wgsl"));
        text.push_str("@group(1) @binding(8) var model_repeat: sampler;\n@group(1) @binding(9) var model_clamp: sampler;\n");
    }
    for i in 0..3 {
        if s.layers[i] > 0 {
            text.push_str(&data::text(&[
                "@group(1) @binding(",
                &decimal(i as u64 + 2),
                ") var model_pic_",
                &decimal(i as u64),
                ": texture_2d_array<f32>;\n",
            ]));
        }
    }
    text.push_str("fn model_picture(in: LitOut) -> vec4f {\nlet m = lit_payloads[in.material].v[3];\nlet dx = dpdx(in.uv); let dy = dpdy(in.uv);\n");
    for i in 0..3 {
        if s.layers[i] > 0 {
            text.push_str(&data::text(&[
                "if (m.x == ",
                &decimal(i as u64 + 1),
                ".0) { return model_sample(model_pic_",
                &decimal(i as u64),
                ", in.uv, u32(m.z), i32(m.y), dx, dy); }\n",
            ]));
        }
    }
    text.push_str("return vec4f(1.0);\n}\n");
}

pub(super) fn report(a: &Attached<()>, solids: &Solids, view: &ViewMath, out: &mut Reported<'_>) {
    let s = a.assets.0.borrow();
    out.each(|posed| {
        let class = posed.record.sort >> 56;
        if class & STAND != 0 {
            let m = &s.models[(posed.record.sort >> 40 & 0xffff) as usize];
            let kept = a.seeded(SolidsFault::StandInKept);
            let shown = (!m.ready || kept) && !a.seeded(SolidsFault::StandInUnreported);
            return solids.place(view, posed).filter(|_| shown);
        }
        if class & !(MIRRORED | STOOD) != CLASS {
            return None;
        }
        let m = &s.models[(posed.record.words[1] & SHAPE) as usize];
        let part = ((posed.record.sort >> 32) as u32 & SHAPE) - m.first;
        if !m.ready && (part != 0 || class & STOOD != 0) {
            return None;
        }
        let bounds = if m.ready {
            m.parts[part as usize].bounds
        } else {
            [[-0.5; 3], [0.5; 3]]
        };
        let pose = solids.drawn(posed);
        let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for corner in 0..8 {
            let v = Vec3::new(
                bounds[corner & 1][0],
                bounds[corner >> 1 & 1][1],
                bounds[corner >> 2 & 1][2],
            );
            let [x, y, _] = view.project(pose.transform(v))?;
            rect = [
                rect[0].min(x),
                rect[1].min(y),
                rect[2].max(x),
                rect[3].max(y),
            ];
        }
        let centre = (Vec3::new(bounds[0][0], bounds[0][1], bounds[0][2])
            + Vec3::new(bounds[1][0], bounds[1][1], bounds[1][2]))
            * 0.5;
        Some(Placed::new(rect, view.project(pose.transform(centre))?[2]))
    });
}

pub(super) mod animated {
    use super::*;
    pub(in crate::producer::models) fn register<M: Moving>(
        a: &mut Attached<M>,
        solids: &mut Solids<M>,
        r: &mut Registrar<'_>,
    ) {
        r.look::<ModelLook>();
        // A move can turn an owner's handedness, and with it the winding it is drawn in.
        r.poses();
        a.faults = solids.faults;
        solids.light = Some(r.payload_record(&[0; PAYLOAD]));
        let mut s = a.assets.0.borrow_mut();
        assert!(
            !s.registered,
            "M-owner: give a catalogue to one lit producer"
        );
        s.registered = true;
        // The pools, as an unanimated catalogue records them, and the motion's text.
        let pools = [
            s.layers.iter().any(|n| *n > 0),
            s.layers[0] > 0,
            s.layers[1] > 0,
            s.layers[2] > 0,
        ];
        r.shader_part(2, &pools.map(u32::from));
        if r.records_selection() {
            let sockets = a.motion.animation().borrow().sockets();
            r.shader_part(3, if sockets { &[1] } else { &[] });
        }
        let placeholder = encode(&Material::new([1.0, 0.0, 1.0]));
        assert_eq!(r.payload_record(&placeholder).index(), 1);
        for model in &mut s.models {
            model.geometry =
                Some(r.geometry_capacity(&LAYOUT, model.entry.size[0], model.entry.size[1] * 2));
            model.payloads = model
                .kinds
                .iter()
                .map(|_| r.payload_record(&placeholder))
                .collect();
        }
        let cube = Shape::cuboid(Vec3::splat(0.5));
        let mut vertices = Vec::new();
        cube.bytes(&mut vertices);
        let vertices = vertices
            .chunks_exact(28)
            .flat_map(|v| v.iter().copied().chain([0; 8]))
            .collect();
        let mut indices = cube.indices.clone();
        indices.extend(
            cube.indices
                .chunks_exact(3)
                .flat_map(|t| [t[0], t[2], t[1]]),
        );
        a.placeholder = Some(r.geometry(&LAYOUT, vertices, Some(indices)));
        for (pool, &layers) in s.layers.iter().enumerate().filter(|(_, n)| **n != 0) {
            let size = 256u32 << (pool % 3);
            let levels = size.trailing_zeros() + 1;
            let length = ((u64::from(size) * u64::from(size) * 4 - 1) / 3 * 4) as usize;
            a.pixels[pool] = (0..layers).map(|_| vec![0; length]).collect();
            r.mip_array(
                pool as u32 + 2,
                POOLS[pool],
                [size; 2],
                layers,
                if pool < 3 {
                    Format::Rgba8UnormSrgb
                } else {
                    Format::Rgba8Unorm
                },
                levels,
            );
        }
        if s.layers.iter().any(|n| *n > 0) {
            r.sampler_address(8, Filter::Linear, AddressMode::Repeat, Filter::Linear);
            r.sampler_address(9, Filter::Linear, AddressMode::ClampToEdge, Filter::Linear);
        }
        let model = |mut p: Pipeline| {
            p.vertex = "model_vertex".into();
            p.layout = LAYOUT.to_vec();
            p
        };
        let motion = a.motion.motion();
        if let Some(motion) = &motion {
            motion.borrow_mut().register(r);
        }
        let mut pipeline = |p: Pipeline| {
            if let Some(motion) = &motion {
                motion.borrow_mut().pipeline(r, p)
            } else {
                r.pipeline(p)
            }
        };
        for kind in 0..4 {
            a.pipelines.push(pipeline(model(
                solids.colour(kind, ["lit_opaque", "lit_cutout"][kind / 2]),
            )));
        }
        for kind in 0..4 {
            a.pipelines.push(pipeline(model(solids.depth(kind))));
        }
        a.at = [[0, 4, 0]; 2];
        if let Some((shadows, parts)) = solids.shadows {
            a.at[1] = [a.pipelines.len(), a.pipelines.len() + 4, 0];
            for kind in 0..4 {
                a.pipelines.push(pipeline((parts.read)(
                    model(solids.colour(kind, ["lit_opaque_sun", "lit_cutout_sun"][kind / 2])),
                    &shadows,
                )));
            }
            for kind in 0..4 {
                a.pipelines.push(pipeline(
                    model(solids.depth(kind))
                        .depth_bias(crate::cascade::BIAS.0, crate::cascade::BIAS.1),
                ));
            }
        }
        for (sun, entry) in ["lit_blended", "lit_blended_sun"].into_iter().enumerate() {
            if sun == 1 && solids.shadows.is_none() {
                break;
            }
            a.at[sun][2] = a.pipelines.len();
            for kind in 4..6 {
                let mut p = model(solids.colour(kind, entry))
                    .blend(Blend::Alpha)
                    .depth_write(false)
                    .back_to_front();
                if sun == 1 {
                    let (shadows, parts) = solids.shadows.expect("shadows");
                    p = (parts.read)(p, &shadows);
                }
                a.pipelines.push(pipeline(p));
            }
        }
        for sun in 0..=usize::from(solids.shadows.is_some()) {
            let mut colour = model(solids.colour(0, ["lit_opaque", "lit_opaque_sun"][sun]));
            let mut depth = model(solids.depth(0));
            if sun == 1 {
                let (shadows, parts) = solids.shadows.expect("shadows");
                colour = (parts.read)(colour, &shadows);
                depth = depth.depth_bias(crate::cascade::BIAS.0, crate::cascade::BIAS.1);
            }
            for mut p in [colour, depth] {
                p.vertex = "model_missing_vertex".into();
                a.missing.push(pipeline(p));
            }
        }
        if !a.motion.animation().borrow().sockets() {
            return;
        }
        for sun in 0..=usize::from(solids.shadows.is_some()) {
            for depth in [false, true] {
                for kind in 0..6 {
                    let mut p = if depth {
                        solids.depth(kind.min(3))
                    } else {
                        solids.colour(
                            kind,
                            if kind >= 4 {
                                ["lit_blended", "lit_blended_sun"][sun]
                            } else {
                                [
                                    ["lit_opaque", "lit_cutout"],
                                    ["lit_opaque_sun", "lit_cutout_sun"],
                                ][sun][kind / 2]
                            },
                        )
                    };
                    if !depth && kind >= 4 {
                        p = p.blend(Blend::Alpha).depth_write(false).back_to_front();
                    }
                    if sun == 1 {
                        let (shadows, parts) = solids.shadows.expect("shadows");
                        p = if depth {
                            p.depth_bias(crate::cascade::BIAS.0, crate::cascade::BIAS.1)
                        } else {
                            (parts.read)(p, &shadows)
                        };
                    }
                    a.missing.push(pipeline(p));
                }
            }
        }
    }

    pub(in crate::producer::models) fn draw<M: Moving>(
        a: &Attached<M>,
        solids: &Solids<M>,
        role: Role,
        pass: &mut Pass<'_>,
        at: [usize; 2],
    ) {
        let ([sun, lit], colour) = (at, role == Role::Color);
        let s = a.assets.0.borrow();
        let (every, mut given) = (a.seeded(SolidsFault::EmptyBatches), 0);
        for (i, m) in s.models.iter().enumerate() {
            // Owners whose stand-in was written draw it until the model has arrived.
            if !m.ready || a.seeded(SolidsFault::StandInKept) {
                let key = STAND << 56 | (i as u64) << 40;
                if !a.motion.animation().borrow().sockets() {
                    given +=
                        solids.batches((role, &mut *pass), at, key, m.stands.iter().map(|e| e.0));
                } else {
                    let drawn = solids.drawn.as_ref().expect("registered producer");
                    for &((class, shape), _) in &m.stands {
                        if !colour && (class & (BLENDED | NO_CAST) != 0) {
                            continue;
                        }
                        let kind = if class & BLENDED != 0 {
                            4 | class as usize & 1
                        } else {
                            class as usize & 3
                        };
                        let offset = 2 + 2 * usize::from(solids.shadows.is_some());
                        let p = a.missing[offset
                            + (if colour { lit } else { sun }) * 12
                            + usize::from(!colour) * 6
                            + kind];
                        let p = a.motion.animation().borrow().pick(p, u64::MAX);
                        let held = &solids.shapes[shape].1;
                        let first = key | class << 56 | (shape as u64) << 32;
                        pass.draw(
                            Batch::new(p, drawn.solids)
                                .range(
                                    if class & MIRRORED == 0 {
                                        held.first_index
                                    } else {
                                        held.reversed
                                    },
                                    held.count,
                                )
                                .base_vertex(held.base_vertex)
                                .keys(first..first + (1 << 32)),
                        );
                        given += 1;
                    }
                }
            }
            // And their parts once it has: the placeholder is drawn of the others.
            let stood = m.ready && !a.seeded(SolidsFault::StoodUndrawn)
                || a.seeded(SolidsFault::PlaceholderUnderStandIn);
            for (part, &kind) in m.kinds.iter().enumerate() {
                if !m.ready && part != 0 {
                    continue;
                }
                let kind = if m.ready { kind } else { 0 };
                if !colour && kind >= 4 {
                    continue;
                }
                let pipeline = if !m.ready {
                    a.missing[if colour { lit * 2 } else { sun * 2 + 1 }]
                } else {
                    match (colour, kind >= 4) {
                        (true, false) => a.pipelines[a.at[lit][0] + kind],
                        (true, true) => a.pipelines[a.at[lit][2] + kind - 4],
                        (false, _) => a.pipelines[a.at[sun][1] + kind],
                    }
                };
                let pipeline = a.motion.motion().map_or(pipeline, |motion| {
                    motion.borrow().pick(pipeline, m.entry.handle)
                });
                // A class and winding no owner draws the model in is not submitted.
                for (w, mirrored) in [0, MIRRORED].into_iter().enumerate() {
                    let (geometry, start, count, base) = if m.ready {
                        let p = m.parts[part];
                        (
                            m.geometry.expect("registered"),
                            p.indices[0] + if mirrored == 0 { 0 } else { m.entry.size[1] },
                            p.indices[1],
                            p.vertices[0] as i32,
                        )
                    } else {
                        (
                            a.placeholder.expect("registered"),
                            if mirrored == 0 { 0 } else { 36 },
                            36,
                            0,
                        )
                    };
                    for (c, class) in [CLASS, CLASS | STOOD].into_iter().enumerate() {
                        if !every && (m.drawn[c][w] == 0 || c == 1 && !stood) {
                            continue;
                        }
                        let first =
                            (class | mirrored) << 56 | u64::from(m.first + part as u32) << 32;
                        pass.draw(
                            Batch::new(pipeline, geometry)
                                .range(start, count)
                                .base_vertex(base)
                                .keys(first..first + (1 << 32)),
                        );
                        given += 1;
                    }
                }
            }
        }
        if cfg!(debug_assertions) {
            s.work[0].set(s.work[0].get() + given);
        }
    }

    pub(in crate::producer::models) fn text<M: Moving>(a: &Attached<M>, text: &mut String) {
        let vertex = text[exact_game_core::data::find(text, "@vertex\nfn lit_vertex")
            .expect("vertex")
            ..exact_game_core::data::find(text, "\nfn lit_det").expect("vertex end")]
            .to_owned();
        let vertex = vertex.replaced("lit_vertex", "model_vertex").replaced("@builtin(instance_index)", "@location(3) uv: vec2f, @builtin(instance_index)").replaced("out.material = record.payload;", "out.material = record.word0;\n    out.over = select(0u, record.payload, (record.word1 & 0x80000000u) != 0u);\n    out.uv = uv;");
        *text = text.replaced("@location(3) @interpolate(flat) material: u32,", "@location(3) @interpolate(flat) material: u32,\n    @location(4) uv: vec2f,\n    @location(5) @interpolate(flat) over: u32,");
        *text = text
            .replaced(
                "let m = lit_payloads[in.material].v;",
                "let m = model_material(in);",
            )
            .replaced(
                "let base = m[0].rgb * in.colour.rgb;",
                "let base = m[0].rgb * in.colour.rgb * model_picture(in).rgb;",
            )
            .replaced(
                "lit_payloads[in.material].v[0].a",
                "model_material(in)[0].a * model_picture(in).a",
            );
        text.push_str(&vertex);
        text.push_str(
            &vertex
                .replaced("model_vertex", "model_missing_vertex")
                .replaced("out.material = record.word0;", "out.material = 1u;")
                .replaced(
                    "out.over = select(0u, record.payload, (record.word1 & 0x80000000u) != 0u);",
                    "out.over = 0u;",
                ),
        );
        text.push_str(crate::text::shader!("model.wgsl"));
        let s = a.assets.0.borrow();
        if s.layers.iter().any(|n| *n > 0) {
            text.push_str(crate::text::shader!("model_sampling.wgsl"));
            text.push_str("@group(1) @binding(8) var model_repeat: sampler;\n@group(1) @binding(9) var model_clamp: sampler;\n");
        }
        for i in 0..3 {
            if s.layers[i] > 0 {
                text.push_str(&data::text(&[
                    "@group(1) @binding(",
                    &decimal(i as u64 + 2),
                    ") var model_pic_",
                    &decimal(i as u64),
                    ": texture_2d_array<f32>;\n",
                ]));
            }
        }
        text.push_str("fn model_picture(in: LitOut) -> vec4f {\nlet m = lit_payloads[in.material].v[3];\nlet dx = dpdx(in.uv); let dy = dpdy(in.uv);\n");
        for i in 0..3 {
            if s.layers[i] > 0 {
                text.push_str(&data::text(&[
                    "if (m.x == ",
                    &decimal(i as u64 + 1),
                    ".0) { return model_sample(model_pic_",
                    &decimal(i as u64),
                    ", in.uv, u32(m.z), i32(m.y), dx, dy); }\n",
                ]));
            }
        }
        text.push_str("return vec4f(1.0);\n}\n");
        if let Some(motion) = a.motion.motion() {
            motion.borrow().text(text);
        }
    }

    pub(in crate::producer::models) fn report<M: Moving>(
        a: &Attached<M>,
        solids: &Solids<M>,
        view: &ViewMath,
        out: &mut Reported<'_>,
    ) {
        let s = a.assets.0.borrow();
        let at = (out.view(), out.frame_time());
        if let Some(motion) = a.motion.motion() {
            motion.borrow_mut().refusals(out);
        }
        out.each(|posed| {
            let class = posed.record.sort >> 56;
            if class & STAND != 0 {
                let m = &s.models[(posed.record.sort >> 40 & 0xffff) as usize];
                let kept = a.seeded(SolidsFault::StandInKept);
                let shown = (!m.ready || kept) && !a.seeded(SolidsFault::StandInUnreported);
                if !shown {
                    return None;
                }
                if let Some(matrix) =
                    a.motion
                        .animation()
                        .borrow_mut()
                        .light(at.0, posed.owner, at.1)
                {
                    let (low, high) = solids.shapes[(posed.record.words[1] & SHAPE) as usize]
                        .1
                        .bounds;
                    return bounds_at(
                        view,
                        [[low.x, low.y, low.z], [high.x, high.y, high.z]],
                        matrix?,
                    );
                }
                return solids.place(view, posed);
            }
            if class & !(MIRRORED | STOOD) != CLASS {
                return None;
            }
            let m = &s.models[(posed.record.words[1] & SHAPE) as usize];
            let part = ((posed.record.sort >> 32) as u32 & SHAPE) - m.first;
            if !m.ready && (part != 0 || class & STOOD != 0) {
                return None;
            }
            if m.ready {
                if let Some(motion) = a.motion.motion() {
                    if let Some(placed) =
                        motion
                            .borrow_mut()
                            .report(m.entry.handle, part as usize, posed, at, view)
                    {
                        return placed;
                    }
                }
            }
            let bounds = if m.ready {
                m.parts[part as usize].bounds
            } else {
                [[-0.5; 3], [0.5; 3]]
            };
            if let Some(matrix) = a
                .motion
                .animation()
                .borrow_mut()
                .light(at.0, posed.owner, at.1)
            {
                return bounds_at(view, bounds, matrix?);
            }
            let pose = solids.drawn(posed);
            let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for corner in 0..8 {
                let v = Vec3::new(
                    bounds[corner & 1][0],
                    bounds[corner >> 1 & 1][1],
                    bounds[corner >> 2 & 1][2],
                );
                let [x, y, _] = view.project(pose.transform(v))?;
                rect = [
                    rect[0].min(x),
                    rect[1].min(y),
                    rect[2].max(x),
                    rect[3].max(y),
                ];
            }
            let centre = (Vec3::new(bounds[0][0], bounds[0][1], bounds[0][2])
                + Vec3::new(bounds[1][0], bounds[1][1], bounds[1][2]))
                * 0.5;
            Some(Placed::new(rect, view.project(pose.transform(centre))?[2]))
        });
    }
    fn bounds_at(
        view: &ViewMath,
        bounds: [[f32; 3]; 2],
        matrix: exact_game_asset::skeleton::Matrix,
    ) -> Option<Placed> {
        let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for corner in 0..8 {
            let v = Vec3::new(
                bounds[corner & 1][0],
                bounds[corner >> 1 & 1][1],
                bounds[corner >> 2 & 1][2],
            );
            let [x, y, _] = view.project(matrix.point(v))?;
            rect = [
                rect[0].min(x),
                rect[1].min(y),
                rect[2].max(x),
                rect[3].max(y),
            ];
        }
        let low = Vec3::new(bounds[0][0], bounds[0][1], bounds[0][2]);
        let high = Vec3::new(bounds[1][0], bounds[1][1], bounds[1][2]);
        Some(Placed::new(
            rect,
            view.project(matrix.point((low + high) * 0.5))?[2],
        ))
    }
}
