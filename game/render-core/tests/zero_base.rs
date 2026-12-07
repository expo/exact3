//! W1 check for the zero-`first_instance` fallback (`LLP 1221.000` D4.2):
//! verifies that nonzero-start instance spans rewrite to `first_instance == 0`
//! with 256-byte-aligned scratch bindings while the seeded baseline (fallback
//! off) emits a nonzero `first_instance` span.
use crate::common;
use common::*;
use exact_game_render_core::*;
use exact_gpu_device::{BindingResource, Capabilities, Command, Frame};

struct TwoBand {
    batch_a: Option<Batch>,
    batch_b: Option<Batch>,
}

impl Producer for TwoBand {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("zero_base_two_band");
        r.look::<Ring>();
        r.shader(
            r#"
@vertex fn v(@location(0) p: vec2f, @builtin(instance_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(p + vec2f(f32(exact_record(i).word0) * 0.1, 0.0), 0.5, 1.0);
}
@fragment fn f() -> @location(0) vec4f { return vec4f(0.2, 0.8, 0.4, 1.0); }
"#,
        );
        let layout = [VertexFormat::Float32x2];
        let geometry = r.geometry(&layout, quad(0.25), None);
        let pipe = r.pipeline(Pipeline::new(Role::Color, "v", &layout).fragment("f"));
        self.batch_a = Some(Batch::new(pipe, geometry).keys(0..10));
        self.batch_b = Some(Batch::new(pipe, geometry).keys(10..20));
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, value) in changes.of::<Ring>() {
            if value.is_some() {
                out.set(owner, 0, Draw::new(1).words([1, 0]));
                out.set(owner, 1, Draw::new(11).words([2, 0]));
            } else {
                out.remove(owner, 0);
                out.remove(owner, 1);
            }
        }
    }

    fn draw(&self, _: Role, pass: &mut Pass<'_>) {
        pass.draw(self.batch_a.clone().unwrap());
        pass.draw(self.batch_b.clone().unwrap());
    }

    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

fn render_once(zero_base: bool) -> Frame {
    let mut sim = stage(1);
    direct(&mut sim, 0, |a| a.lit = 1);
    let mut view = view(64, 64);
    let mut r = Renderer::new(Capabilities::default(), 1, 1);
    r.set_zero_base_instance(zero_base);
    r.add(TwoBand {
        batch_a: None,
        batch_b: None,
    });
    advance(&mut r, &mut sim, &mut [&mut view], 0);
    r.frame(&sim, &view, 0.0, target(1, 1))
}

#[test]
fn zero_base_rewrites_nonzero_instance_spans_with_256_byte_alignment() {
    let off = render_once(false);
    let saw_nonzero_off = off.commands.iter().any(|c| match c {
        Command::Draw(_, s) | Command::DrawIndexed(_, _, s) => s.start > 0,
        _ => false,
    });
    assert!(
        saw_nonzero_off,
        "seeded baseline without zero_base must emit a nonzero first_instance span"
    );

    let on = render_once(true);
    let mut draw_count = 0usize;
    for c in &on.commands {
        match c {
            Command::Draw(_, s) | Command::DrawIndexed(_, _, s) => {
                assert_eq!(s.start, 0, "zero_base must emit first_instance == 0");
                assert!(s.end > 0);
                draw_count += 1;
            }
            Command::CreateBindGroup(_, _, entries) => {
                for entry in entries {
                    if let BindingResource::Buffer(_, offset, len) = entry.resource {
                        assert_eq!(offset % 256, 0, "scratch offset must be 256-byte aligned");
                        assert!(len > 0);
                    }
                }
            }
            _ => {}
        }
    }
    assert!(
        draw_count >= 2,
        "expected both bands to draw, got {draw_count}"
    );
}
