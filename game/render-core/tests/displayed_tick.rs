//! The optional displayed-time uniform preserves ordinary frames.
mod common;
use common::*;
use exact_game_render_core::*;
use exact_gpu_device::Command;

struct Probe(bool);
impl Producer for Probe {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("displayed time");
        r.look::<Ring>();
        if self.0 {
            r.displayed_tick();
            r.displayed_tick();
        }
        r.shader("@vertex fn vertex() -> @builtin(position) vec4f { return vec4f(0.0); }");
        r.pipeline(Pipeline::new(Role::DepthOnly, "vertex", &[]));
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}
struct Second;
impl Producer for Second {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("second displayed-time requester");
        r.displayed_tick();
        r.shader("@vertex fn vertex() -> @builtin(position) vec4f { return vec4f(0.0); }");
        r.pipeline(Pipeline::new(Role::DepthOnly, "vertex", &[]));
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}
fn law(asked: bool) -> Check {
    let (mut s, mut v) = (stage(1), view(32, 32));
    let mut r = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 1);
    r.add(Probe(asked));
    if asked {
        r.add(Second);
    }
    advance(&mut r, &mut s, &mut [&mut v], 4);
    for (phase, expected) in [
        (0.0, [3, 0, 0, 0]),
        (0.5, [3, 0, 128, 0]),
        (1.0, [4, 0, 0, 0]),
    ] {
        let frame = r.frame(&s, &v, phase, target(0, 1));
        let found = frame.commands.iter().find_map(|c| match c {
            Command::WriteBuffer { bytes, .. } if bytes.length == 352 => {
                let at = bytes.offset as usize + 336;
                Some(std::array::from_fn::<_, 4, _>(|i| {
                    u32::from_le_bytes(frame.bytes[at + i * 4..at + i * 4 + 4].try_into().unwrap())
                }))
            }
            _ => None,
        });
        ensure!(
            found == Some(expected),
            "displayed tick and phase: {found:?}"
        );
    }
    for shader in r.shaders() {
        ensure!(
            shader.text.matches("time: vec4u").count() == usize::from(asked),
            "one time field per requester"
        );
    }
    r.rebuild(2);
    let frame = r.frame(&s, &v, 0.5, target(0, 2));
    let tail = frame.commands.iter().find_map(|c| match c {
        Command::WriteBuffer { bytes, .. } if bytes.length == 352 => {
            Some(&frame.bytes[bytes.offset as usize + 336..(bytes.offset + bytes.length) as usize])
        }
        _ => None,
    });
    ensure!(
        tail == Some(
            [3u32, 0, 128, 0]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .as_slice()
        ),
        "time survives rebuild with its value"
    );
    Ok(())
}
#[test]
fn displayed_tick_reaches_the_uniform_once_and_survives_rebuild() {
    law(true).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_absent_uniform_is_refused() {
    refused(law(false), "displayed tick and phase");
}

fn zero(seed: bool) -> Check {
    let (mut s, mut v) = (stage(1), view(32, 32));
    let mut r = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 1);
    r.add(Probe(true));
    advance(&mut r, &mut s, &mut [&mut v], 0);
    for phase in [0.0, 0.5, 1.0] {
        let mut frame = r.frame(&s, &v, phase, target(0, 1));
        for command in &frame.commands {
            if let Command::WriteBuffer { bytes, .. } = command {
                if bytes.length == 352 {
                    let at = bytes.offset as usize + 336;
                    if seed {
                        frame.bytes[at] = 1;
                    }
                    ensure!(
                        frame.bytes[at..at + 16] == [0; 16],
                        "time precedes the first tick"
                    );
                }
            }
        }
    }
    Ok(())
}
#[test]
fn the_initial_frame_never_reads_a_future_tick() {
    zero(false).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_initial_time_advance_is_refused() {
    refused(zero(true), "first tick");
}
