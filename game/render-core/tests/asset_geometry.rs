use crate::common::{advance, stage, target, view};
use exact_game_2d::Sprite;
use exact_game_core::{Sim, View};
use exact_game_render_core::*;
use exact_gpu_device::{
    Buffer, BufferUsage, Capabilities, Command, Frame, Handle, IndexFormat, Kind, Topology,
};
use std::{cell::RefCell, rc::Rc};

type Kept = Rc<RefCell<Option<(GeometryId, PayloadId)>>>;
struct Reserved(Kept);
impl Producer for Reserved {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("reserved");
        r.look::<Sprite>();
        r.payload(16);
        let p = r.payload_record(&[0; 16]);
        let g = r.geometry_capacity(&[VertexFormat::Float32x3], 3, 3);
        *self.0.borrow_mut() = Some((g, p));
        r.shader("@vertex fn v(@location(0) p:vec3f)->@builtin(position) vec4f{return vec4f(p,1);}@fragment fn f()->@location(0) vec4f{return vec4f(1);}");
        r.pipeline(Pipeline::new(Role::Color, "v", &[VertexFormat::Float32x3]).fragment("f"));
    }
    fn sync(&mut self, _: &Changes<'_>, out: &mut Records<'_>) {
        let (g, _) = self.0.borrow().unwrap();
        out.vertices(g, 2, &[4; 12]);
    }
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

#[test]
fn capacity_is_not_uploaded_until_arrival_and_replays_afterwards() {
    let ids = Kept::default();
    let mut r = Renderer::new(Capabilities::default(), 1, 17);
    r.add(Reserved(ids.clone()));
    let (g, p) = ids.borrow().unwrap();
    r.write_payload(p, &[1; 16]);
    let initial = r.upload();
    let (vertex, _) = allocation(&initial, BufferUsage::VERTEX);
    let (index, size) = allocation(&initial, BufferUsage::INDEX);
    assert_eq!(size, 12);
    assert!(writes(&initial, vertex).is_empty());
    assert!(writes(&initial, index).is_empty());
    let vertices = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    r.write_vertices(g, 0, &vertices);
    r.write_indices(g, 0, &[0, 1, 2]);
    let frame = r.upload();
    let indices = [0u32, 1, 2].map(u32::to_le_bytes).concat();
    assert_eq!(writes(&frame, vertex), [(0, vertices.as_slice())]);
    assert_eq!(writes(&frame, index), [(0, indices.as_slice())]);
    assert!(r.upload().commands.is_empty());
    r.rebuild(2);
    let replay = r.upload();
    let (vertex, _) = allocation(&replay, BufferUsage::VERTEX);
    let (index, _) = allocation(&replay, BufferUsage::INDEX);
    assert_eq!(writes(&replay, vertex), [(0, vertices.as_slice())]);
    assert_eq!(writes(&replay, index), [(0, indices.as_slice())]);
}

#[test]
fn a_rebuild_during_arrival_replays_only_the_ranges_that_arrived() {
    let ids = Kept::default();
    let mut r = Renderer::new(Capabilities::default(), 1, 18);
    r.add(Reserved(ids.clone()));
    let (g, _) = ids.borrow().unwrap();
    r.write_vertices(g, 1, &[0; 12]);
    // The producer writes the next vertex through Records during sync.
    advance(&mut r, &mut stage(1), &mut [&mut view(8, 8)], 1);
    r.write_indices(g, 1, &[1]);
    r.upload();
    r.write_indices(g, 1, &[2]);
    r.write_indices(g, 2, &[0]);
    r.rebuild(2);
    let frame = r.upload();
    let (vertex, _) = allocation(&frame, BufferUsage::VERTEX);
    let (index, _) = allocation(&frame, BufferUsage::INDEX);
    let arrived = [[0; 12], [4; 12]].concat();
    assert_eq!(writes(&frame, vertex), [(12, arrived.as_slice())]);
    assert_eq!(writes(&frame, index), [(4, &[2, 0, 0, 0, 0, 0, 0, 0][..])]);
}

fn allocation(frame: &Frame, usage: BufferUsage) -> (Handle<Buffer>, u64) {
    frame
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateBuffer(h, d) if d.usage.contains(usage) => Some((*h, d.size)),
            _ => None,
        })
        .unwrap()
}

type Writes<'a> = Vec<(u64, &'a [u8])>;

fn writes(frame: &Frame, handle: Handle<Buffer>) -> Writes<'_> {
    frame
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::WriteBuffer {
                buffer,
                offset,
                bytes,
            } if *buffer == handle => {
                let start = bytes.offset as usize;
                Some((*offset, &frame.bytes[start..start + bytes.length as usize]))
            }
            _ => None,
        })
        .collect()
}

struct Triangles {
    vertices: u32,
    indices: Vec<u32>,
    batch: Rc<RefCell<Option<Batch>>>,
}

impl Producer for Triangles {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("triangles");
        r.look::<Sprite>();
        r.shader("@vertex fn v(@location(0) p:vec2f)->@builtin(position) vec4f{return vec4f(p,0.5,1);}@fragment fn f()->@location(0) vec4f{return vec4f(1,0,0,1);}");
        let layout = [VertexFormat::Float32x2];
        let mut vertices = vec![0; self.vertices as usize * 8];
        // Only the last three vertices cover the target.
        let triangle = [-1f32, -1., 3., -1., -1., 3.].map(f32::to_le_bytes);
        let last = vertices.len() - 24;
        vertices[last..].copy_from_slice(triangle.as_flattened());
        let geometry = r.geometry(&layout, vertices, Some(std::mem::take(&mut self.indices)));
        let pipeline = r.pipeline(Pipeline::new(Role::Color, "v", &layout).fragment("f"));
        *self.batch.borrow_mut() = Some(Batch::new(pipeline, geometry));
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, _) in changes.of::<Sprite>() {
            out.set(owner, 0, Draw::new(0));
        }
    }
    fn draw(&self, _: Role, pass: &mut Pass<'_>) {
        pass.draw(self.batch.borrow().clone().unwrap());
    }
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

struct Scene {
    renderer: Renderer,
    sim: Sim,
    view: View,
    batch: Rc<RefCell<Option<Batch>>>,
}

impl Scene {
    fn new(vertices: u32, indices: Vec<u32>) -> Self {
        let mut renderer = Renderer::new(Capabilities::default(), 1, 19);
        let batch = Rc::default();
        renderer.add(Triangles {
            vertices,
            indices,
            batch: Rc::clone(&batch),
        });
        let (mut sim, mut view) = (stage(1), view(8, 8));
        advance(&mut renderer, &mut sim, &mut [&mut view], 1);
        Self {
            renderer,
            sim,
            view,
            batch,
        }
    }

    fn geometry(&self) -> GeometryId {
        self.batch.borrow().as_ref().unwrap().geometry
    }

    fn subrange(&self, first: u32, count: u32, base: i32) {
        let mut batch = self.batch.borrow_mut();
        let current = batch.take().unwrap();
        *batch = Some(current.range(first, count).base_vertex(base));
    }

    fn frame(&mut self, generation: u32) -> Frame {
        self.renderer
            .frame(&self.sim, &self.view, 1., target(0, generation))
    }
}

fn indices(frame: &Frame) -> (IndexFormat, u64, Writes<'_>) {
    let (handle, format, size) = frame
        .commands
        .iter()
        .find_map(|c| match c {
            Command::SetIndexBuffer(h, f, 0, n) => Some((h, *f, *n)),
            _ => None,
        })
        .expect("an index binding");
    (format, size, writes(frame, *handle))
}

#[test]
fn list_indices_use_the_highest_reference_and_exclude_padding_from_draws() {
    for (highest, format, size) in [
        (65_535, IndexFormat::Uint16, 6),
        (65_536, IndexFormat::Uint32, 12),
    ] {
        let values = [highest - 2, highest - 1, highest];
        let mut scene = Scene::new(65_537, values.into());
        let bytes = match format {
            IndexFormat::Uint16 => vec![253, 255, 254, 255, 255, 255, 0, 0],
            IndexFormat::Uint32 => values.map(u32::to_le_bytes).concat(),
        };
        for generation in [1, 2] {
            if generation == 2 {
                scene.renderer.rebuild(generation);
            }
            let frame = scene.frame(generation);
            assert_eq!(indices(&frame), (format, size, vec![(0, bytes.as_slice())]));
            assert_eq!(allocation(&frame, BufferUsage::INDEX).1, bytes.len() as u64);
            assert!(frame.commands.iter().any(|c| {
                matches!(c, Command::CreateRenderPipeline(_, d) if d.topology == Topology::TriangleList && d.strip_index.is_none())
            }));
            assert!(frame.commands.iter().any(|c| {
                matches!(c, Command::DrawIndexed(span, 0, _) if span.start == 0 && span.end == 3)
            }));
            assert!(indices(&scene.frame(generation)).2.is_empty());
        }
    }
}

fn wall(trim_tip: u32) -> Scene {
    let mut faces = vec![0, 1, 2, 4, 5, trim_tip, 0, 2, 3];
    faces.extend([0, 1, 2, 0, 2, 3]);
    Scene::new(trim_tip + 1, faces)
}

#[test]
fn near_and_far_faces_share_one_upload() {
    for (tip, format) in [(6, IndexFormat::Uint16), (65_536, IndexFormat::Uint32)] {
        let mut scene = wall(tip);
        scene.subrange(0, 9, 0);
        let near = scene.frame(1);
        scene.subrange(9, 6, 0);
        let far = scene.frame(1);

        let (vertex, _) = allocation(&near, BufferUsage::VERTEX);
        let (index, _) = allocation(&near, BufferUsage::INDEX);
        for buffer in [vertex, index] {
            assert_eq!(writes(&near, buffer).len(), 1);
            assert!(writes(&far, buffer).is_empty());
        }
        for (frame, expected) in [(&near, 0..9), (&far, 9..15)] {
            assert!(frame
                .commands
                .iter()
                .any(|c| matches!(c, Command::SetVertexBuffer(0, h, 0, _) if *h == vertex)));
            assert!(frame.commands.iter().any(|c| {
                matches!(c, Command::SetIndexBuffer(h, f, 0, _) if (*h, *f) == (index, format))
            }));
            let draws = frame.commands.iter().filter_map(|c| match c {
                Command::DrawIndexed(span, base, _) => Some((span.start..span.end, *base)),
                _ => None,
            });
            assert_eq!(draws.collect::<Vec<_>>(), [(expected, 0)]);
        }
    }
}

#[test]
#[should_panic(expected = "draw a range inside the geometry registered")]
fn seeded_far_faces_start_at_a_byte_offset() {
    let mut scene = wall(6);
    scene.subrange(9 * 2, 6, 0);
    scene.frame(1);
}

#[test]
fn a_long_list_with_an_odd_start_and_base_vertex_stays_compact() {
    let mut scene = Scene::new(7, [0, 2, 3, 6].repeat(16_385));
    scene.subrange(65_537, 3, -2);
    let frame = scene.frame(1);
    let (format, bytes, _) = indices(&frame);
    assert_eq!((format, bytes), (IndexFormat::Uint16, 65_540 * 2));
    assert!(frame.commands.iter().any(|c| {
        matches!(c, Command::DrawIndexed(span, -2, _) if span.start == 65_537 && span.end == 65_540)
    }));
}

#[test]
#[should_panic(expected = "write whole vertices inside the geometry registered")]
fn seeded_write_to_the_padding_is_refused() {
    let mut scene = Scene::new(3, vec![0, 1, 2]);
    scene.renderer.write_indices(scene.geometry(), 3, &[1]);
}

#[test]
#[should_panic(expected = "index the vertices given")]
fn seeded_rewrite_past_the_vertices_is_refused_before_narrowing() {
    let mut scene = Scene::new(3, vec![0, 1, 2]);
    scene.renderer.write_indices(scene.geometry(), 2, &[65_536]);
}

#[test]
#[should_panic(expected = "draw a range inside the geometry registered")]
fn seeded_padding_is_not_an_extra_index() {
    let mut scene = Scene::new(3, vec![0, 1, 2]);
    scene.subrange(0, 4, 0);
    scene.frame(1);
}

#[test]
#[should_panic(expected = "index the vertices given")]
fn seeded_strip_restart_is_invalid_in_a_triangle_list() {
    Scene::new(3, vec![0, u32::MAX, 2]);
}

#[test]
fn rewriting_short_indices_preserves_neighbors_and_can_widen_on_demand() {
    let mut scene = Scene::new(65_537, vec![5, 7, 9, 11, 13, 15, 17, 19, 21]);
    let geometry = scene.geometry();
    let original = scene.frame(1);
    assert_eq!(indices(&original).0, IndexFormat::Uint16);
    let (compact, _) = allocation(&original, BufferUsage::INDEX);
    scene.renderer.write_indices(geometry, 3, &[2, 6]);
    scene.renderer.write_indices(geometry, 8, &[23]);
    let frame = scene.frame(1);
    assert_eq!(
        indices(&frame).2,
        [(4, &[9, 0, 2, 0, 6, 0, 15, 0][..]), (16, &[23, 0, 0, 0])]
    );
    scene.renderer.write_indices(geometry, 2, &[65_536]);
    let wide = [5u32, 7, 65_536, 2, 6, 15, 17, 19, 23]
        .map(u32::to_le_bytes)
        .concat();
    for generation in [1, 2] {
        if generation == 2 {
            scene.renderer.rebuild(2);
        }
        let frame = scene.frame(generation);
        if generation == 1 {
            assert!(frame.commands.iter().any(|c| {
                matches!(c, Command::Destroy(Kind::Buffer, h) if h.index == compact.index && h.generation == compact.generation)
            }));
        }
        assert_eq!(
            indices(&frame),
            (IndexFormat::Uint32, 36, vec![(0, &wide[..])])
        );
        assert!(indices(&scene.frame(generation)).2.is_empty());
    }
}

#[test]
#[should_panic(expected = "draw a range inside the geometry registered")]
fn seeded_rewrite_invalidates_the_reach_of_a_packed_subrange() {
    let mut scene = Scene::new(7, vec![0, 2, 3, 6, 0]);
    scene.subrange(1, 3, -2);
    let geometry = scene.geometry();
    scene.frame(1);
    scene.renderer.write_indices(geometry, 1, &[1]);
    scene.frame(1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_last_vertex_survives_both_index_formats_on_the_device() {
    use crate::common::device::{attach, draw, open};
    for highest in [65_535, 65_536] {
        let Some(mut device) = open("index boundary") else {
            return;
        };
        attach(&mut device, 0, [8, 8]).unwrap();
        let mut scene = Scene::new(highest + 1, vec![highest - 2, highest - 1, highest]);
        let pixels = draw(&mut device, scene.frame(1), 0).unwrap();
        assert_eq!(pixels, vec![[255, 0, 0, 255]; 64]);
    }
}
