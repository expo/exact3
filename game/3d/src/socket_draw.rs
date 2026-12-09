//! Device rows and reports share one composed attachment matrix.
use super::*;
#[cfg(not(exact_baked_shaders))]
use exact_game_core::data::Replaced;

#[cfg(not(exact_baked_shaders))]
pub(super) fn text<const ENABLED: bool>(text: &mut String) {
    text.push_str(crate::text::shader!("sockets.wgsl"));
    for (entry, replace) in [
        ("model_vertex", "socket_vertex"),
        ("model_missing_vertex", "socket_missing_vertex"),
        ("lit_vertex", "socket_stand_vertex"),
        ("animated_vertex", "animated_vertex"),
    ] {
        let start = exact_game_core::data::find(text, &["@vertex\nfn ", entry].concat())
            .expect("model vertex");
        let end =
            start + exact_game_core::data::find(&text[start..], "\n}").expect("vertex end") + 2;
        let original = text[start..end].to_owned();
        let normal_start = exact_game_core::data::find(&original, "out.normal = ").expect("normal");
        let normal_end = normal_start + original[normal_start..].find(';').expect("normal end");
        let normal = &original[normal_start + "out.normal = ".len()..normal_end];
        let body = original.replaced(entry, replace)
            .replaced("var out: LitOut;", "    let socket = socket_row(record.payload, (record.word1 & 0x20000000u) != 0u);\n    var out: LitOut;")
            .replaced("exact_world(pose, at)", "socket_point(socket, pose, at)")
            .replaced("exact_world(pose, deformation.position)", "socket_point(socket, pose, deformation.position)")
            .replaced(&original[normal_start..=normal_end], &[
                "    out.normal = socket_normal(socket, ",
                if entry == "animated_vertex" { "deformation.normal" } else { "normal" },
                ", ", normal, ");"
            ].concat())
            .replaced("return out;", "    if (socket.flag.x < 0.0) { out.position = vec4f(0.0, 0.0, 2.0, 1.0); }\n    if (socket.flag.x > 0.0) { out.animated_mirror ^= u32(socket_mirrors(socket)) ^ u32(lit_mirrors(pose.scale)); }\n    return out;");
        let body = if entry == "lit_vertex" {
            body.replaced("socket_row(record.payload,", "socket_row(record.word0,")
        } else {
            body
        };
        if entry == replace {
            text.replace_range(start..end, &body);
        } else {
            text.push_str(&body);
        }
    }
}
fn encoded(matrix: Option<Matrix>) -> [u8; 64] {
    let mut bytes = [0; 64];
    if let Some(matrix) = matrix {
        super::super::bytes::encode_into(std::iter::once(&matrix), &mut bytes[..48]);
    }
    bytes[48..52].copy_from_slice(&if matrix.is_some() { 1.0f32 } else { -1.0f32 }.to_le_bytes());
    bytes
}
pub(super) fn frame<const ENABLED: bool>(
    s: &mut Sockets<ENABLED>,
    at: &FrameAt,
    out: &mut FrameData<'_>,
) {
    let v = match s.views.iter().position(|v| v.id == at.view) {
        Some(v) => v,
        None => {
            s.views.push(SocketView {
                id: at.view,
                dirty: s
                    .rows
                    .iter()
                    .filter(|r| r.key.0.is_none_or(|id| id == at.view))
                    .map(|r| r.key.clone())
                    .collect(),
                reset: vec![],
            });
            s.views.len() - 1
        }
    };
    for key in std::mem::take(&mut s.fresh_hosts) {
        if let Some((before, now)) = out.pair(key.0, &key.1, 1) {
            s.pose_pair(&key, before, now, at.tick);
        }
    }
    let mut candidates = Vec::new();
    for key in &s.pending {
        if key.0.is_none_or(|id| id == at.view) {
            insert(&mut candidates, key.clone());
        }
    }
    #[cfg(debug_assertions)]
    {
        s.palettes.borrow_mut().work.socket_candidates += s.pending.len() as u64;
    }
    for key in s.playing.iter().chain(
        s.moving
            .iter()
            .filter(|key| s.playing.binary_search(key).is_err()),
    ) {
        let h = s
            .hosts
            .binary_search_by(|h| h.key.cmp(key))
            .expect("named host");
        for key in &s.hosts[h].children {
            #[cfg(debug_assertions)]
            {
                s.palettes.borrow_mut().work.socket_candidates += 1;
            }
            if key.0.is_none_or(|id| id == at.view) {
                insert(&mut candidates, key.clone());
            }
        }
    }
    s.palettes.borrow_mut().frame(at, out);
    for key in &candidates {
        s.evaluate(key, (at.tick, at.phase));
    }
    {
        let p = s.palettes.borrow();
        s.playing.retain(|key| {
            p.find(key.0, &key.1)
                .is_some_and(|i| p.playing.binary_search(&i).is_ok())
        });
    }
    s.pending
        .retain(|key| key.0.is_some_and(|id| id != at.view));
    s.moving.retain(|key| {
        s.hosts
            .binary_search_by(|h| h.key.cmp(key))
            .is_ok_and(|h| s.hosts[h].tick >= at.tick)
    });
    if out.fresh() {
        s.views[v].dirty = s
            .rows
            .iter()
            .filter(|r| r.key.0.is_none_or(|id| id == at.view))
            .map(|r| r.key.clone())
            .collect();
    }
    let capacity = s.palettes.borrow().capacity;
    for slot in s.views[v].reset.drain(..).filter(|slot| *slot < capacity) {
        out.write(14, u64::from(slot) * 64, &[0; 64]);
    }
    let mut pending = std::mem::take(&mut s.views[v].dirty);
    for key in pending.drain(..) {
        let Some(matrix) = s.evaluate(&key, (at.tick, at.phase)) else {
            continue;
        };
        let slot = s.palettes.borrow().find(key.0, &key.1);
        if let Some(slot) = slot {
            out.write(14, slot as u64 * 64, &encoded(matrix));
            #[cfg(debug_assertions)]
            {
                s.palettes.borrow_mut().work.socket_written += 1;
            }
            out.moving();
        }
    }
    s.views[v].dirty = pending;
}

pub(super) fn report<const ENABLED: bool>(
    s: &mut Sockets<ENABLED>,
    handle: u64,
    part: usize,
    posed: &Posed<'_>,
    at: (Option<ViewId>, (Tick, f32)),
    view: &ViewMath,
) -> Option<Option<Placed>> {
    let Some(matrix) = s.evaluate(&(at.0, posed.owner.clone()), at.1) else {
        return s
            .palettes
            .borrow_mut()
            .report(handle, part, posed, at, view);
    };
    let Some(matrix) = matrix else {
        return Some(None);
    };
    if let Some(result) = draw::report_at(
        &mut s.palettes.borrow_mut(),
        handle,
        part,
        posed,
        at,
        view,
        matrix,
    ) {
        return Some(result);
    }
    let bytes = &s.geometry[s.geometry.binary_search_by_key(&handle, |s| s.0).ok()?].1;
    let record = exact_game_asset::model::ModelRecord::read(bytes).ok()?;
    let part = record.part(part as u32)?;
    let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut depth = 0.0;
    for v in 0..part.vertices[1] {
        let start = (part.vertices[0] + v) as usize * 36;
        let bytes = &record.vertices()[start..start + 12];
        let coord = |i| f32::from_le_bytes(bytes[i..i + 4].try_into().expect("coordinate"));
        let Some([x, y, z]) = view.project(matrix.point(Vec3::new(coord(0), coord(4), coord(8))))
        else {
            return Some(None);
        };
        rect = [
            rect[0].min(x),
            rect[1].min(y),
            rect[2].max(x),
            rect[3].max(y),
        ];
        depth += z / part.vertices[1] as f32;
    }
    Some(Some(Placed::new(rect, depth)))
}
