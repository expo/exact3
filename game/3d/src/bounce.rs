//! First diffuse reflection from broad horizontal surfaces (LLP 1183.007 L2).
#[cfg(not(exact_baked_shaders))]
use exact_game_core::data::{find, Replaced};
use exact_game_core::{components, math::Vec3, Owner};
use exact_game_render_core::{Changes, PayloadId, Records, Registrar};

/// An upward-facing rectangle. The author supplies the light leaving the
/// surface, including its reflectance. A zero extent disables the patch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BouncePatch {
    /// World-space centre, in metres.
    pub centre: Vec3,
    /// Half widths along world X and Z, in metres.
    pub half_size: [f32; 2],
    /// Linear RGB in candela per square metre.
    pub radiance: [f32; 3],
}

/// One global look for [`crate::Solids::diffuse_bounce`]. Each receiver sees
/// the patches directly. Place them in the same open space as the receiver.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiffuseBounce {
    pub patches: [BouncePatch; 4],
}

components! { looks: [DiffuseBounce], }

impl DiffuseBounce {
    fn encode(&self) -> [u8; 128] {
        let mut bytes = [0; 128];
        for (p, rows) in self.patches.iter().zip(bytes.as_chunks_mut::<32>().0) {
            let c = p.centre;
            let [x, z] = p.half_size;
            let [r, g, b] = p.radiance;
            assert!(
                p.half_size.iter().chain(&p.radiance).all(|&v| v >= 0.),
                "negative bounce size or radiance"
            );
            for (v, word) in [c.x, c.y, c.z, x, r, g, b, z]
                .into_iter()
                .zip(rows.as_chunks_mut::<4>().0)
            {
                assert!(v.is_finite(), "non-finite bounce patch");
                word.copy_from_slice(&v.to_le_bytes());
            }
        }
        bytes
    }
}

pub(crate) trait Bouncing {
    fn register(
        &mut self,
        r: &mut Registrar<'_>,
        light: &mut Option<PayloadId>,
        initial: &[u8; 128],
    );
    #[cfg(not(exact_baked_shaders))]
    fn text(&self, text: &mut String);
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>);
}

#[derive(Default)]
pub(crate) struct State {
    slot: Option<PayloadId>,
    owner: Option<Owner>,
}

impl Bouncing for State {
    fn register(
        &mut self,
        r: &mut Registrar<'_>,
        light: &mut Option<PayloadId>,
        initial: &[u8; 128],
    ) {
        light.get_or_insert_with(|| r.payload_record(initial));
        r.look::<DiffuseBounce>();
        let slot = r.payload_record(&[0; 128]);
        r.shader_part(21, &[1, slot.index()]);
        self.slot = Some(slot);
    }

    #[cfg(not(exact_baked_shaders))]
    fn text(&self, text: &mut String) {
        let slot = self.slot.expect("bounce registered").index();
        text.push_str(crate::text::shader!("bounce.wgsl"));
        add_bounce(text, slot);
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        if out.view().is_some() {
            return;
        }
        let mut update = None;
        for (owner, value) in changes.of::<DiffuseBounce>() {
            if let Some(value) = value {
                update = Some(value.encode());
                self.owner = Some(owner.clone());
            } else if self.owner.as_ref() == Some(owner) {
                self.owner = None;
                update = Some([0; 128]);
            }
        }
        if let Some(bytes) = update {
            out.update_payload(self.slot.expect("bounce registered"), &bytes);
        }
    }
}

#[cfg(not(exact_baked_shaders))]
fn add_bounce(text: &mut String, slot: u32) {
    // Leave any model occlusion multiplier outside both ambient terms.
    let anchor = "c += ambient * l[4].w";
    assert!(find(text, anchor).is_some(), "ambient light sum");
    let light = format!("(1.0 - metallic) * (1.0 - ed) * base * lit_bounce(in.world, n, {slot}u)");
    *text = text.replaced(anchor, &format!("c += (ambient * l[4].w + {light})"));
}

#[cfg(test)]
#[path = "bounce_tests.rs"]
mod tests;
