//! Isolate a target and compare its samples to the frontmost opaque pieces.
//! Reflected copies and post effects have no physical owner in this pass.
use super::*;
use exact_game_id_pass::{build_geometry_id_frame, decode_id, IdDrawItem, IdScene, IdVertex};
use exact_game_native::{held, Command, Options};
use exact_game_render_core::ViewMath;
use exact_gpu_device::{Capabilities, Device, Format, ReplyBody, SubmissionId};
use exact_gpu_wgpu::WgpuDevice;
use serde_json::{json, Value};

fn source(name: &str) -> Value {
    let (file, symbol, field) = match name {
        "slide" | "slide-frame" => ("hall.rs", "chute", Some("slide_x")),
        "walker" => ("guests.rs", "walk", Some("walker_x")),
        "guests" => ("guests.rs", "visitors", Some("visitors")),
        _ => ("hall.rs", "meshes", None),
    };
    json!({"object":name,"source":format!("game/fixtures/greybox/examples/baths/{file}#{symbol}"),"field":field})
}

struct Part {
    owner: usize,
    name: &'static str,
    material: exact_game_3d::Material,
}

fn geometry(shot: Shot, tick: u64, view: &ViewMath) -> (IdScene, Vec<&'static str>, Vec<Part>) {
    let [width, height] = view.size();
    let mut scene = IdScene {
        width,
        height,
        items: Vec::new(),
    };
    let mut names = vec!["background"];
    let mut parts = Vec::new();
    let mvp = std::array::from_fn(|i| std::array::from_fn(|j| view.matrix()[4 * i + j]));
    let meshes = hall::meshes();
    hall::instances(shot, tick, |name, index, pose| {
        let shape = &meshes[index].0;
        let owner = name.split('.').next().unwrap();
        let owner = names.iter().position(|s| *s == owner).unwrap_or_else(|| {
            names.push(owner);
            names.len() - 1
        });
        parts.push(Part {
            owner,
            name,
            material: shot.material(name).apply(meshes[index].1),
        });
        let vertices = shape
            .vertices
            .iter()
            .map(|v| {
                let v = pose.transform(v.position);
                IdVertex {
                    position: [v.x, v.y, v.z],
                    uv: [0.; 2],
                }
            })
            .collect();
        scene.items.push(IdDrawItem {
            id: parts.len() as u32,
            mvp,
            vertices,
            indices: shape.indices.clone(),
            alpha_mask: None,
        });
    });
    (scene, names, parts)
}

fn render(device: &mut impl Device, scene: &IdScene, base: u32) -> Result<Vec<u8>, String> {
    use std::time::{Duration, Instant};
    let frame = build_geometry_id_frame(scene, base, device.generation(), u64::from(base))
        .map_err(|e| format!("ID scene: {e:?}"))?;
    let submission = SubmissionId(u64::from(base));
    device.submit(submission, &frame);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback {
                    id,
                    width,
                    height,
                    format: Format::Rgba8Unorm,
                    bytes,
                } if reply.submission == submission
                    && id == u64::from(base)
                    && [width, height] == [scene.width, scene.height]
                    && bytes.len() == (width * height * 4) as usize =>
                {
                    return Ok(bytes)
                }
                ReplyBody::Refused(r) => return Err(r.reason),
                ReplyBody::Fault { reason, .. } => return Err(reason),
                ReplyBody::DeviceLost { .. } | ReplyBody::Readback { .. } => {
                    return Err("lost or mismatched ID frame".into())
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Err("timed out reading the ID pass".into())
}

pub fn inspect(
    world: &exact_game_native::World,
    drawn: &held::Drawn,
    point: [u32; 2],
    target: &str,
) -> Result<Value, String> {
    let [w, h] = drawn.report.pixels;
    let [x, y] = point;
    if x >= w || y >= h || w > 4096 || h > 4096 {
        return Err(format!("pick inside {w}x{h} at up to 4096 pixels per side"));
    }
    let view = world.session.view(exact_game_native::VIEW)?;
    let (camera, _) = view.camera().ok_or("missing camera")?;
    let view = ViewMath::of(camera, [w, h]);
    let read = world.sim().world();
    let shot = *read.resource::<Shot>();
    let trip = *read.resource::<Trip>();
    let tick = read.tick().0;
    let (mut scene, names, parts) = geometry(shot, tick, &view);
    let wanted = names
        .iter()
        .position(|n| n == &target)
        .filter(|&i| i > 0)
        .ok_or_else(|| format!("choose a target from {}", names[1..].join(", ")))?;
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default()))?;
    let front = render(&mut device, &scene, 1)?;
    // Keep the isolated draw disjoint from the still-resident full frame.
    let next = 64 + 16 * scene.items.len() as u32;
    scene
        .items
        .retain(|m| parts[m.id as usize - 1].owner == wanted);
    let isolated = render(&mut device, &scene, next)?;
    let id = |p: &[u8; 4]| -> Result<usize, String> {
        let k = decode_id(*p)
            .map_err(|e| format!("ID pixel: {e:?}"))?
            .unwrap_or(0) as usize;
        if k > parts.len() {
            return Err("unknown object in ID pass".into());
        }
        Ok(k)
    };
    let (front, _) = front.as_chunks::<4>();
    let (isolated, _) = isolated.as_chunks::<4>();
    let hit = id(&front[(y * w + x) as usize])?;
    let owner = |k: usize| if k == 0 { 0 } else { parts[k - 1].owner };
    let mut counts = vec![0u32; names.len()];
    for (p, q) in isolated.iter().zip(front) {
        if owner(id(p)?) == wanted {
            counts[owner(id(q)?)] += 1;
        }
    }
    if counts[0] != 0 {
        return Err("isolated pixels missing from the full ID frame".into());
    }
    let total = counts.iter().sum::<u32>();
    let visible = counts[wanted];
    let mut by: Vec<_> = (1..names.len())
        .filter(|&k| k != wanted && counts[k] > 0)
        .collect();
    by.sort_by_key(|&k| std::cmp::Reverse(counts[k]));
    let blockers: Vec<_> = by
        .into_iter()
        .map(|k| json!({"pixels":counts[k],"owner":source(names[k])}))
        .collect();
    let eye = camera.pose.translation;
    Ok(json!({
        "tick":tick,"hash":format!("{:016x}",drawn.hash),"pixels":[w,h],
        "sound":drawn.sound,
        "settings":{"slide_x":shot.slide_x,"walker_x":shot.walker_x,"visitors":shot.visitors},
        "phase":trip.phase(),"can_ride":trip.can_ride(shot.slide_x),
        "eye":[eye.x,eye.y,eye.z],"point":point,"hit":(hit!=0).then(||source(names[owner(hit)])),
        "material":(hit!=0).then(||finish::describe(parts[hit-1].name, parts[hit-1].material)),
        "target":source(target),"visible_pixels":visible,"projected_pixels":total,
        "blocked_by":blockers,"pass":"opaque_geometry"
    }))
}

pub fn run(
    options: &Options<Baths>,
    mut args: impl Iterator<Item = String>,
) -> Result<Value, String> {
    let xy = args.next().ok_or("use --pick X,Y")?;
    let (x, y) = xy.split_once(',').ok_or("use --pick X,Y")?;
    let point = [
        x.parse().map_err(|_| "expected a pixel x")?,
        y.parse().map_err(|_| "expected a pixel y")?,
    ];
    let mut args = args.peekable();
    let target = if args.peek().is_some_and(|s| s == "--target") {
        args.next();
        args.next().ok_or("expected a target name")?
    } else {
        "slide".into()
    };
    let command = Command::parse(std::iter::once("--held".to_owned()).chain(args))?;
    if command.window || command.hash {
        return Err("pick is offscreen and already reports the hash".into());
    }
    let (mut world, drawn) = held::run(options, &command)?;
    let report = inspect(&world, &drawn, point, &target)?;
    held::write(&command, &mut world, &drawn)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_walker_blocks_same_slide() {
        if let Err(reason) = pollster::block_on(WgpuDevice::new(Capabilities::default())) {
            eprintln!("unverified on this host: {reason}");
            return;
        }
        let shot = parse(include_str!("crossing.json")).unwrap();
        let probe = |shot, tick| {
            let args = ["480,270", "--size", "960x540", "--ticks", tick];
            run(&options(shot), args.into_iter().map(String::from)).unwrap()
        };
        let clear = probe(shot, "160");
        let blocked = probe(shot, "240");
        assert_eq!(clear["hit"]["object"], "slide");
        assert_eq!(clear["target"]["field"], "slide_x");
        assert!(clear["visible_pixels"].as_u64().unwrap() > 0);
        assert_eq!(clear["projected_pixels"], blocked["projected_pixels"]);
        assert_eq!(blocked["hit"]["object"], "walker");
        assert_eq!(blocked["hit"]["field"], "walker_x");
        assert_eq!(blocked["visible_pixels"], 0);
        assert_eq!(
            blocked["blocked_by"][0]["pixels"],
            blocked["projected_pixels"]
        );
        assert_eq!(blocked["blocked_by"][0]["owner"], blocked["hit"]);
        let moved = probe(
            Shot {
                eye: shot.eye - V::X * 0.8,
                ..shot
            },
            "240",
        );
        assert_eq!(moved["hit"]["object"], "slide");
        assert!(moved["visible_pixels"].as_u64().unwrap() > 0);
        let changed = probe(
            Shot {
                walker_x: 5.25,
                ..shot
            },
            "240",
        );
        assert!(changed["visible_pixels"].as_u64().unwrap() > 0);
        assert_eq!(changed["projected_pixels"], clear["projected_pixels"]);
    }

    #[test]
    fn seeded_wrong_view_and_target() {
        let opt = options(Shot::default());
        for args in [
            ["100,30", "--size", "100x60"],
            ["0,0", "--target", "ghost"],
            ["0,0", "--size", "8000x20"],
        ] {
            assert!(run(&opt, args.into_iter().map(String::from)).is_err());
        }
    }
}
