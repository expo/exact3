//! All orders include invalid ones. Compare each operation, native weak references, binary
//! credits and the retirement queue with an independent lifetime after every step.
use super::*;
use std::rc::Weak;

#[derive(Clone, Copy, Debug)]
enum Step {
    Texture,
    View,
    Attach,
    DrawPresent,
    DestroyTexture,
    DestroyView,
    Detach,
    Complete,
}
use Step::*;

#[derive(Default)]
struct ObjectLife<T> {
    live: bool,
    weak: Weak<T>,
    until: u64,
}

impl<T> ObjectLife<T> {
    fn new() -> Self {
        Self {
            live: false,
            weak: Weak::new(),
            until: 0,
        }
    }
    fn create(&mut self, object: &Rc<T>) {
        self.live = true;
        self.weak = Rc::downgrade(object);
    }
    fn destroy(&mut self, serial: u64) {
        self.live = false;
        self.until = serial;
    }
    fn check(&self, completed: u64, name: &str) {
        assert_eq!(
            self.weak.strong_count() != 0,
            self.live || self.until > completed,
            "{name} retained outside its lifetime"
        );
    }
}

fn permutations(values: &mut [Step], i: usize, f: &mut impl FnMut(&[Step])) {
    if i == values.len() {
        f(values);
        return;
    }
    for j in i..values.len() {
        values.swap(i, j);
        permutations(values, i + 1, f);
        values.swap(i, j);
    }
}

struct Order {
    texture: ObjectLife<resources::Texture>,
    view: ObjectLife<resources::View>,
    surface: Weak<ffi::NativeSurface>,
    attached: bool,
    group: bool,
    last: u64,
    serial: u64,
    done: u64,
    index: u32,
}

impl Order {
    fn new(d: &VulkanDevice, index: u32) -> Self {
        Self {
            texture: ObjectLife::new(),
            view: ObjectLife::new(),
            surface: Weak::new(),
            attached: false,
            group: false,
            last: 0,
            serial: d.serial,
            done: d.completed,
            index,
        }
    }

    fn step(&mut self, d: &mut VulkanDevice, step: Step) {
        let index = self.index;
        let mut cmd = Vec::new();
        let mut accepted = true;
        let mut work = false;
        match step {
            Texture => {
                let mut f = setup(index, SIZE, 1);
                let Command::CreateTexture(_, desc) = &mut f.commands[0] else {
                    unreachable!()
                };
                desc.usage = desc.usage | TextureUsage::TEXTURE_BINDING;
                cmd.push(f.commands.remove(0));
                work = true;
            }
            View => {
                accepted = self.texture.live;
                cmd.extend([
                    Command::CreateTextureView(Handle::new(index, 1), Handle::new(index, 1)),
                    Command::CreateBindGroup(
                        Handle::new(index, 1),
                        Handle::new(0, 1),
                        vec![Binding {
                            binding: 0,
                            resource: BindingResource::Texture(Handle::new(index, 1)),
                        }],
                    ),
                ]);
            }
            Attach => {
                attach(d, 0);
                self.surface = Rc::downgrade(&d.surfaces[&0].native);
                self.attached = true;
            }
            DrawPresent => {
                accepted = self.texture.live && self.view.live && self.attached;
                cmd = draw(index, 1, 199);
                cmd.push(Command::Present {
                    target: PresentTarget::Surface {
                        surface: SurfaceId(0),
                        texture: Handle::new(index, 1),
                    },
                });
                work = true;
            }
            DestroyTexture | DestroyView => {
                let texture = matches!(step, DestroyTexture);
                accepted = if texture {
                    self.texture.live
                } else {
                    self.view.live
                };
                cmd.push(Command::Destroy(
                    if texture {
                        Kind::Texture
                    } else {
                        Kind::TextureView
                    },
                    Handle::new(index, 1),
                ));
            }
            Detach => {
                let ok = self.attached;
                assert_eq!(d.detach_surface(SurfaceId(0)).is_ok(), ok);
                if ok {
                    self.attached = false;
                }
            }
            Complete => {
                let r = output(d);
                assert!(r.is_empty(), "{r:?}");
                self.done = self.serial;
                d.cx.trace.borrow_mut().held = Some((self.done, u32::MAX));
            }
        }
        if !cmd.is_empty() {
            let before = d.cx.trace.borrow().boundary.as_ref().unwrap().calls.len();
            d.submit(SubmissionId(1), &frame(cmd));
            let r = d.poll();
            if accepted {
                committed(&r, 1);
                self.serial += u64::from(work);
                let key = |k: Kind| (k as u32, index);
                match step {
                    Texture => {
                        let Object::Texture(t) = &d.objects[&key(Kind::Texture)] else {
                            unreachable!()
                        };
                        self.texture.create(t);
                    }
                    View => {
                        let Object::TextureView(v) = &d.objects[&key(Kind::TextureView)] else {
                            unreachable!()
                        };
                        self.view.create(v);
                        self.group = true;
                    }
                    DestroyTexture => self.texture.destroy(self.serial),
                    DestroyView => self.view.destroy(self.serial),
                    DrawPresent => self.last = self.serial,
                    _ => {}
                }
            } else {
                assert!(
                    matches!(
                        &r[..],
                        [Reply {
                            body: ReplyBody::Refused(_),
                            ..
                        }]
                    ),
                    "{r:?}"
                );
                // Poll may observe a held completion. Refusal itself records no Vulkan work.
                assert!(
                    d.cx.trace.borrow().boundary.as_ref().unwrap().calls[before..]
                        .iter()
                        .all(|p| *p == ffi::Point::Completed)
                );
            }
        }
        self.texture.check(self.done, "texture");
        self.view.check(self.done, "view");
        // The native surface lives exactly as long as its attachment.
        assert_eq!(
            self.surface.strong_count() != 0,
            self.attached,
            "surface ownership"
        );
        assert_eq!((d.serial, d.completed), (self.serial, self.done));
        if self.attached {
            assert_eq!(d.surfaces[&0].account().unwrap().last, self.last);
        }
        account(d);
    }

    fn finish(self, d: &mut VulkanDevice) {
        output(d);
        if self.attached {
            d.detach_surface(SurfaceId(0)).unwrap();
        }
        let cmds = [
            (self.texture.live, Kind::Texture),
            (self.view.live, Kind::TextureView),
            (self.group, Kind::BindGroup),
        ]
        .into_iter()
        .filter(|(live, _)| *live)
        .map(|(_, kind)| Command::Destroy(kind, Handle::new(self.index, 1)))
        .collect();
        d.submit(SubmissionId(2), &frame(cmds));
        committed(&d.poll(), 2);
        assert!(d.retired.is_empty());
        assert_eq!(
            (
                self.texture.weak.strong_count(),
                self.view.weak.strong_count()
            ),
            (0, 0)
        );
        // Detach closed the surface, whatever image the window system still shows.
        assert!(
            self.surface.upgrade().is_none(),
            "a detached surface was kept"
        );
    }
}

fn scheduler(seed: trace::Seed) -> VulkanDevice {
    let mut d = open(false, false);
    d.cx.trace.borrow_mut().seed = seed;
    d.submit(
        SubmissionId(0),
        &frame(vec![Command::CreateBindGroupLayout(
            Handle::new(0, 1),
            vec![BindingLayout {
                binding: 0,
                kind: BindingKind::Texture,
                visibility: Stages::Fragment,
            }],
        )]),
    );
    committed(&d.poll(), 0);
    // A compatible render pass stays cached across orders on the first-generation path.
    if d.profile().rendering == Path::Legacy {
        let warm = u32::MAX;
        let mut f = setup(warm, SIZE, 1);
        f.commands.pop();
        f.commands.extend([
            Command::Destroy(Kind::TextureView, Handle::new(warm, 1)),
            Command::Destroy(Kind::Texture, Handle::new(warm, 1)),
        ]);
        d.submit(SubmissionId(9), &f);
        committed(&output(&mut d), 9);
    }
    d
}

fn orders(seed: trace::Seed, exhaustive: bool) -> usize {
    let mut d = scheduler(seed);
    let mut count = 0;
    let mut run = |steps: &[Step], prefill: bool| {
        let mut order = Order::new(&d, count as u32);
        let before = {
            let t = d.cx.trace.borrow();
            t.created - t.destroyed
        };
        d.cx.trace.borrow_mut().held = Some((d.completed, u32::MAX));
        if prefill {
            for s in [Texture, View, Attach, DrawPresent] {
                order.step(&mut d, s);
            }
        }
        for &s in steps {
            order.step(&mut d, s);
        }
        order.finish(&mut d);
        let mut t = d.cx.trace.borrow_mut();
        assert_eq!(
            t.created - t.destroyed,
            before,
            "unbalanced native objects after {steps:?}"
        );
        let b = t.boundary.as_mut().unwrap();
        b.events.clear();
        b.calls.clear();
        count += 1;
    };
    if exhaustive {
        permutations(
            &mut [
                Texture,
                View,
                Attach,
                DrawPresent,
                DestroyTexture,
                DestroyView,
                Detach,
                Complete,
            ],
            0,
            &mut |steps| run(steps, false),
        );
        permutations(
            &mut [DrawPresent, DestroyTexture, DestroyView, Detach, Complete],
            0,
            &mut |steps| run(steps, true),
        );
    } else {
        run(&[DestroyTexture, Complete, DestroyView], true);
    }
    clean(d);
    count
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_surface_lifetime_sweep() {
    let count = orders(trace::Seed::None, true);
    eprintln!("{count} lifetime orders");
    assert_eq!(count, 40_320 + 120);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "texture retained outside its lifetime")]
fn validated_seeded_surface_lifetime_sweep() {
    orders(trace::Seed::RetainTexture, false);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "view retained outside its lifetime")]
fn validated_seeded_group_retaining_a_destroyed_view() {
    orders(trace::Seed::RetainView, false);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_a_group_releases_destroyed_bindings_after_presentation() {
    named_bindings(false);
}

fn named_bindings(retain: bool) {
    let mut d = open(false, false);
    if retain {
        d.cx.trace.borrow_mut().seed = trace::Seed::RetainBinding;
    }
    attach(&mut d, 0);
    let mut f = setup(0, SIZE, 1);
    let h = 7;
    f.commands.extend([
        Command::CreateBuffer(
            Handle::new(h, 1),
            BufferDesc {
                size: 256,
                usage: BufferUsage::UNIFORM,
            },
        ),
        Command::CreateSampler(
            Handle::new(h, 1),
            SamplerDesc {
                address: AddressMode::ClampToEdge,
                mag: Filter::Nearest,
                min: Filter::Nearest,
                mipmap: Filter::Nearest,
                compare: None,
            },
        ),
        Command::CreateBindGroupLayout(
            Handle::new(h, 1),
            vec![
                BindingLayout {
                    binding: 0,
                    kind: BindingKind::Uniform,
                    visibility: Stages::Vertex,
                },
                BindingLayout {
                    binding: 1,
                    kind: BindingKind::Sampler,
                    visibility: Stages::Fragment,
                },
            ],
        ),
        Command::CreateBindGroup(
            Handle::new(h, 1),
            Handle::new(h, 1),
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(Handle::new(h, 1), 0, 256),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Sampler(Handle::new(h, 1)),
                },
            ],
        ),
        present(0),
    ]);
    d.cx.trace.borrow_mut().held = Some((0, u32::MAX));
    d.submit(SubmissionId(1), &f);
    committed(&d.poll(), 1);
    let r = Resources {
        live: &d.objects,
        staged: &Objects::default(),
    };
    let buffer = Rc::downgrade(r.buffer(h));
    let sampler = Rc::downgrade(r.sampler(h));
    d.submit(
        SubmissionId(2),
        &frame(vec![
            Command::Destroy(Kind::Buffer, Handle::new(h, 1)),
            Command::Destroy(Kind::Sampler, Handle::new(h, 1)),
        ]),
    );
    committed(&d.poll(), 2);
    assert!(buffer.upgrade().is_some() && sampler.upgrade().is_some());
    output(&mut d);
    assert!(
        buffer.upgrade().is_none() && sampler.upgrade().is_none(),
        "group retained a destroyed binding"
    );
    let mut commands = draw(0, 1, 44);
    commands.insert(1, Command::SetBindGroup(0, Handle::new(h, 1)));
    commands.push(present(0));
    d.submit(SubmissionId(3), &frame(commands));
    committed(&output(&mut d), 3);
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "group retained a destroyed binding")]
fn validated_seeded_group_retaining_a_destroyed_binding() {
    named_bindings(true);
}
