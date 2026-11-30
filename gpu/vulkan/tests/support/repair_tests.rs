//! Framebuffer identity, the constructor that runs, and the one-entry-point modules a driver
//! receives.
use super::*;
use crate::{
    model::{self, Model},
    trace::Seed,
};

/// Two views of one texture each render; the first is destroyed and retired while a pass
/// through the second is still in flight. The second view's framebuffer must survive.
fn two_views(seed: Seed) {
    use Command::*;
    model::select(Some(Model::RenderPass1));
    let mut d = native(Capabilities::default());
    assert_eq!(d.profile().rendering, Path::Legacy);
    d.cx.trace.borrow_mut().seed = seed;
    let (texture, a, b) = (Handle::new(0, 1), Handle::new(0, 1), Handle::new(1, 1));
    let pass = |view| {
        BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view,
                resolve: None,
                load: ColorLoad::Clear([1., 0., 0., 1.].map(Scalar::new)),
                store: Store::Store,
            }],
            depth: None,
            reads: vec![],
            pass: 0,
        })
    };
    let desc = TextureDesc {
        size: Size {
            width: 3,
            height: 2,
        },
        format: Format::Rgba8Unorm,
        usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
        samples: SampleCount::One,
        layers: 0,
    };
    let frame = |commands| Frame {
        commands,
        bytes: vec![],
    };
    let setup = frame(vec![
        CreateTexture(texture, desc),
        CreateTextureView(a, texture),
        CreateTextureView(b, texture),
        pass(a),
        EndRenderPass,
        pass(b),
        EndRenderPass,
    ]);
    replay(&mut d, SubmissionId(1), &setup);
    let through_b = frame(vec![
        pass(b),
        EndRenderPass,
        ReadTexture { texture, into: 1 },
    ]);
    d.cx.trace.borrow_mut().held = Some((1, u32::MAX));
    d.submit(SubmissionId(2), &through_b);
    d.submit(
        SubmissionId(3),
        &frame(vec![Destroy(Kind::TextureView, a.into_unit())]),
    );
    d.submit(SubmissionId(4), &through_b);
    d.cx.trace.borrow_mut().held = Some((2, u32::MAX));
    d.cx.wait(2).unwrap();
    d.poll();
    assert_eq!(
        d.completed, 2,
        "the pass through the second view is in flight"
    );
    let framebuffers = d.passes.counts().1;
    d.cx.trace.borrow_mut().held = None;
    d.cx.wait(d.serial).unwrap();
    d.poll();
    model::select(None);
    assert_eq!(
        framebuffers, 1,
        "retiring one view destroyed another view's framebuffer in flight"
    );
    assert_clean(d, "two views");
}

trait Unit {
    fn into_unit(self) -> Handle<()>;
}
impl Unit for Handle<TextureView> {
    fn into_unit(self) -> Handle<()> {
        Handle::new(self.index, self.generation)
    }
}

#[test]
fn retiring_one_view_keeps_another_views_framebuffer_in_flight() {
    two_views(Seed::None);
}

#[test]
#[should_panic(expected = "destroyed another view's framebuffer")]
fn seeded_views_sharing_one_identity_are_refused() {
    two_views(Seed::AliasedViews);
}

/// Every baked module declares one entry point, the reflected one, and each built-in once,
/// which is what the Adreno 620 driver compiles.
#[test]
fn every_baked_module_holds_one_entry_point_and_each_built_in_once() {
    let mut modules = 0;
    for (_, shader) in baked() {
        shader.verify().unwrap();
        for words in &shader.modules {
            let (mut entries, mut built_ins) = (0, std::collections::BTreeMap::new());
            let mut i = 5;
            while i < words.len() {
                let (count, opcode) = ((words[i] >> 16) as usize, words[i] & 0xffff);
                // OpEntryPoint, and OpDecorate <target> BuiltIn <value>.
                if opcode == 15 {
                    entries += 1;
                }
                if opcode == 71 && count == 4 && words[i + 2] == 11 {
                    *built_ins.entry(words[i + 3]).or_insert(0) += 1;
                }
                i += count;
            }
            assert_eq!(entries, 1, "{:?}", shader.reflection.key);
            assert!(built_ins.values().all(|&n| n == 1), "{built_ins:?}");
            modules += 1;
        }
    }
    assert!(modules >= 20, "{modules} modules checked");
    eprintln!("{modules} baked modules hold one entry point each");
}

/// A module holding two entry points, as the single-module bake made, is refused by name
/// before `vkCreateShaderModule`.
#[test]
fn seeded_module_with_two_entry_points_is_refused_before_the_driver() {
    let mut d = native(Capabilities::default());
    let (_, mut shader) = baked()
        .into_iter()
        .find(|(_, s)| s.modules.len() >= 2)
        .unwrap();
    let words = &shader.modules[0];
    let mut i = 5;
    while words[i] & 0xffff != 15 {
        i += (words[i] >> 16) as usize;
    }
    let entry = words[i..i + (words[i] >> 16) as usize].to_vec();
    shader.modules[0].splice(i..i, entry);
    shader.manifest_sha256 = shader.digest();
    let made = d.cx.trace.borrow().created;
    let error = d.register(vec![shader]).unwrap_err();
    assert!(error.contains("more than one entry point"), "{error}");
    assert_eq!(
        d.cx.trace.borrow().created,
        made,
        "no shader module was made"
    );
}

/// Renders to more targets than the cache bound, then lets the work complete: the cache keeps
/// no more than the bound, and a target rendered again after eviction reads back.
fn many_targets(unbounded: bool) {
    use Command::*;
    model::select(Some(Model::RenderPass1));
    let mut d = native(Capabilities::default());
    d.passes.unbounded = unbounded;
    let n = crate::legacy::BOUND as u32 + 8;
    let mut commands = Vec::new();
    let pass = |i: u32| {
        BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view: Handle::new(i, 1),
                resolve: None,
                load: ColorLoad::Clear([0., 1., 0., 1.].map(Scalar::new)),
                store: Store::Store,
            }],
            depth: None,
            reads: vec![],
            pass: 0,
        })
    };
    for i in 0..n {
        let desc = TextureDesc {
            size: Size {
                width: 2,
                height: 1,
            },
            format: Format::Rgba8Unorm,
            usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
            samples: SampleCount::One,
            layers: 0,
        };
        commands.extend([
            CreateTexture(Handle::new(i, 1), desc),
            CreateTextureView(Handle::new(i, 1), Handle::new(i, 1)),
            pass(i),
            EndRenderPass,
        ]);
    }
    replay(
        &mut d,
        SubmissionId(1),
        &Frame {
            commands,
            bytes: vec![],
        },
    );
    d.cx.wait(d.serial).unwrap();
    d.poll();
    let (_, framebuffers) = d.passes.counts();
    let again = Frame {
        commands: vec![
            pass(0),
            EndRenderPass,
            ReadTexture {
                texture: Handle::new(0, 1),
                into: 1,
            },
        ],
        bytes: vec![],
    };
    let replies = replay(&mut d, SubmissionId(2), &again);
    model::select(None);
    assert!(replies.iter().any(|r| matches!(&r.body, ReplyBody::Readback { bytes, .. } if *bytes == [0, 255, 0, 255].repeat(2))));
    assert!(
        framebuffers <= crate::legacy::BOUND,
        "the cache holds {framebuffers} framebuffers past its bound"
    );
    assert_clean(d, "many targets");
}

#[test]
fn the_render_object_cache_keeps_no_more_than_its_bound() {
    many_targets(false);
}

#[test]
#[should_panic(expected = "past its bound")]
fn seeded_unbounded_cache_is_refused() {
    many_targets(true);
}
