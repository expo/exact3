//! Pre-rotation transform geometry and baked SPIR-V shader words (LLP 1187.001 B3).
use ash::vk;
use exact_gpu_device::Size;

/// Surface orientation relative to the display panel's natural upright orientation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Rotation {
    #[default]
    Identity,
    Rotate90,
    Rotate180,
    Rotate270,
}

impl Rotation {
    /// Maps a Vulkan `preTransform` bitmask to its rotation class (`INHERIT` draws upright).
    pub fn from_transform(flags: vk::SurfaceTransformFlagsKHR) -> Option<Self> {
        use vk::SurfaceTransformFlagsKHR as T;
        match flags {
            T::IDENTITY | T::INHERIT => Some(Self::Identity),
            T::ROTATE_90 => Some(Self::Rotate90),
            T::ROTATE_180 => Some(Self::Rotate180),
            T::ROTATE_270 => Some(Self::Rotate270),
            _ => None,
        }
    }

    pub fn is_rotated(self) -> bool {
        self != Self::Identity
    }

    pub fn is_quarter(self) -> bool {
        matches!(self, Self::Rotate90 | Self::Rotate270)
    }

    /// Physical swapchain extent in natural orientation for user-seen `size`.
    pub fn chain_size(self, size: Size) -> Size {
        if self.is_quarter() {
            Size {
                width: size.height,
                height: size.width,
            }
        } else {
            size
        }
    }

    /// Fragment push constants `[col0.x, col0.y, col1.x, col1.y, bias.x, bias.y]` mapping
    /// swapchain UV `(u_c, v_c)` (`(0,0)` top-left to `(1,1)` bottom-right) back to upright source UV.
    pub fn push_floats(self) -> [f32; 6] {
        match self {
            Self::Identity => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            Self::Rotate90 => [0.0, -1.0, 1.0, 0.0, 0.0, 1.0],
            Self::Rotate180 => [-1.0, 0.0, 0.0, -1.0, 1.0, 1.0],
            Self::Rotate270 => [0.0, 1.0, -1.0, 0.0, 1.0, 0.0],
        }
    }

    /// Encodes [`Self::push_floats`] as raw bytes in host endianness for `vkCmdPushConstants`.
    pub fn push_bytes(self) -> [u8; 24] {
        let mut out = [0u8; 24];
        for (slot, val) in out.chunks_exact_mut(4).zip(self.push_floats()) {
            slot.copy_from_slice(&val.to_ne_bytes());
        }
        out
    }

    /// Pure coordinate transform used to verify CPU-side expected rotation against GPU output.
    #[cfg(test)]
    pub fn source_coords(self, dst_x: u32, dst_y: u32, src_size: Size) -> (u32, u32) {
        match self {
            Self::Identity => (dst_x, dst_y),
            Self::Rotate90 => (dst_y, src_size.height - 1 - dst_x),
            Self::Rotate180 => (src_size.width - 1 - dst_x, src_size.height - 1 - dst_y),
            Self::Rotate270 => (src_size.width - 1 - dst_y, dst_x),
        }
    }
}

/// Validated SPIR-V 1.0 fullscreen-triangle vertex shader (`199` words).
/// Computes `uv = vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2)` (`(0,0), (2,0), (0,2)`)
/// and `gl_Position = vec4(uv * 2.0 - 1.0, 0.0, 1.0)` (`(-1,-1), (3,-1), (-1,3)`).
pub(crate) const VERT_WORDS: &[u32] = &[
    0x07230203, 0x00010000, 0x000d000a, 0x0000002c, 0x00000000, 0x00020011, 0x00000001, 0x0006000b,
    0x00000001, 0x4c534c47, 0x6474732e, 0x3035342e, 0x00000000, 0x0003000e, 0x00000000, 0x00000001,
    0x0008000f, 0x00000000, 0x00000004, 0x6e69616d, 0x00000000, 0x0000000c, 0x00000018, 0x0000001d,
    0x00040047, 0x0000000c, 0x0000000b, 0x0000002a, 0x00040047, 0x00000018, 0x0000001e, 0x00000000,
    0x00050048, 0x0000001b, 0x00000000, 0x0000000b, 0x00000000, 0x00030047, 0x0000001b, 0x00000002,
    0x00020013, 0x00000002, 0x00030021, 0x00000003, 0x00000002, 0x00030016, 0x00000006, 0x00000020,
    0x00040017, 0x00000007, 0x00000006, 0x00000002, 0x00040015, 0x0000000a, 0x00000020, 0x00000001,
    0x00040020, 0x0000000b, 0x00000001, 0x0000000a, 0x0004003b, 0x0000000b, 0x0000000c, 0x00000001,
    0x0004002b, 0x0000000a, 0x0000000e, 0x00000001, 0x0004002b, 0x0000000a, 0x00000010, 0x00000002,
    0x00040020, 0x00000017, 0x00000003, 0x00000007, 0x0004003b, 0x00000017, 0x00000018, 0x00000003,
    0x00040017, 0x0000001a, 0x00000006, 0x00000004, 0x0003001e, 0x0000001b, 0x0000001a, 0x00040020,
    0x0000001c, 0x00000003, 0x0000001b, 0x0004003b, 0x0000001c, 0x0000001d, 0x00000003, 0x0004002b,
    0x0000000a, 0x0000001e, 0x00000000, 0x0004002b, 0x00000006, 0x00000020, 0x40000000, 0x0004002b,
    0x00000006, 0x00000022, 0x3f800000, 0x0004002b, 0x00000006, 0x00000025, 0x00000000, 0x00040020,
    0x00000029, 0x00000003, 0x0000001a, 0x0005002c, 0x00000007, 0x0000002b, 0x00000022, 0x00000022,
    0x00050036, 0x00000002, 0x00000004, 0x00000000, 0x00000003, 0x000200f8, 0x00000005, 0x0004003d,
    0x0000000a, 0x0000000d, 0x0000000c, 0x000500c4, 0x0000000a, 0x0000000f, 0x0000000d, 0x0000000e,
    0x000500c7, 0x0000000a, 0x00000011, 0x0000000f, 0x00000010, 0x0004006f, 0x00000006, 0x00000012,
    0x00000011, 0x000500c7, 0x0000000a, 0x00000014, 0x0000000d, 0x00000010, 0x0004006f, 0x00000006,
    0x00000015, 0x00000014, 0x00050050, 0x00000007, 0x00000016, 0x00000012, 0x00000015, 0x0003003e,
    0x00000018, 0x00000016, 0x0005008e, 0x00000007, 0x00000021, 0x00000016, 0x00000020, 0x00050083,
    0x00000007, 0x00000024, 0x00000021, 0x0000002b, 0x00050051, 0x00000006, 0x00000026, 0x00000024,
    0x00000000, 0x00050051, 0x00000006, 0x00000027, 0x00000024, 0x00000001, 0x00070050, 0x0000001a,
    0x00000028, 0x00000026, 0x00000027, 0x00000025, 0x00000022, 0x00050041, 0x00000029, 0x0000002a,
    0x0000001d, 0x0000001e, 0x0003003e, 0x0000002a, 0x00000028, 0x000100fd, 0x00010038,
];

/// Validated SPIR-V 1.0 pre-rotation fragment shader sampling with push-constant transform (`252` words).
/// Word `[240]` is `OpImageSampleExplicitLod` (`0x00070058`, opcode `88`) with `Lod` (`0x2`) `0.0`.
pub(crate) const FRAG_WORDS: &[u32] = &[
    0x07230203, 0x00010000, 0x000d000a, 0x00000033, 0x00000000, 0x00020011, 0x00000001, 0x0006000b,
    0x00000001, 0x4c534c47, 0x6474732e, 0x3035342e, 0x00000000, 0x0003000e, 0x00000000, 0x00000001,
    0x0007000f, 0x00000004, 0x00000004, 0x6e69616d, 0x00000000, 0x0000000b, 0x0000002a, 0x00030010,
    0x00000004, 0x00000007, 0x00040047, 0x0000000b, 0x0000001e, 0x00000000, 0x00050048, 0x00000012,
    0x00000000, 0x00000023, 0x00000000, 0x00050048, 0x00000012, 0x00000001, 0x00000023, 0x00000010,
    0x00030047, 0x00000012, 0x00000002, 0x00040047, 0x0000002a, 0x0000001e, 0x00000000, 0x00040047,
    0x0000002e, 0x00000022, 0x00000000, 0x00040047, 0x0000002e, 0x00000021, 0x00000000, 0x00020013,
    0x00000002, 0x00030021, 0x00000003, 0x00000002, 0x00030016, 0x00000006, 0x00000020, 0x00040017,
    0x00000007, 0x00000006, 0x00000002, 0x00040020, 0x0000000a, 0x00000001, 0x00000007, 0x0004003b,
    0x0000000a, 0x0000000b, 0x00000001, 0x00040015, 0x0000000c, 0x00000020, 0x00000000, 0x0004002b,
    0x0000000c, 0x0000000d, 0x00000000, 0x00040020, 0x0000000e, 0x00000001, 0x00000006, 0x00040017,
    0x00000011, 0x00000006, 0x00000004, 0x0004001e, 0x00000012, 0x00000011, 0x00000007, 0x00040020,
    0x00000013, 0x00000009, 0x00000012, 0x0004003b, 0x00000013, 0x00000014, 0x00000009, 0x00040015,
    0x00000015, 0x00000020, 0x00000001, 0x0004002b, 0x00000015, 0x00000016, 0x00000000, 0x00040020,
    0x00000017, 0x00000009, 0x00000011, 0x0004002b, 0x0000000c, 0x0000001c, 0x00000001, 0x0004002b,
    0x00000015, 0x00000024, 0x00000001, 0x00040020, 0x00000025, 0x00000009, 0x00000007, 0x00040020,
    0x00000029, 0x00000003, 0x00000011, 0x0004003b, 0x00000029, 0x0000002a, 0x00000003, 0x00090019,
    0x0000002b, 0x00000006, 0x00000001, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00000000,
    0x0003001b, 0x0000002c, 0x0000002b, 0x00040020, 0x0000002d, 0x00000000, 0x0000002c, 0x0004003b,
    0x0000002d, 0x0000002e, 0x00000000, 0x0004002b, 0x00000006, 0x00000031, 0x00000000, 0x00050036,
    0x00000002, 0x00000004, 0x00000000, 0x00000003, 0x000200f8, 0x00000005, 0x00050041, 0x0000000e,
    0x0000000f, 0x0000000b, 0x0000000d, 0x0004003d, 0x00000006, 0x00000010, 0x0000000f, 0x00050041,
    0x00000017, 0x00000018, 0x00000014, 0x00000016, 0x0004003d, 0x00000011, 0x00000019, 0x00000018,
    0x0007004f, 0x00000007, 0x0000001a, 0x00000019, 0x00000019, 0x00000000, 0x00000001, 0x0005008e,
    0x00000007, 0x0000001b, 0x0000001a, 0x00000010, 0x00050041, 0x0000000e, 0x0000001d, 0x0000000b,
    0x0000001c, 0x0004003d, 0x00000006, 0x0000001e, 0x0000001d, 0x0007004f, 0x00000007, 0x00000021,
    0x00000019, 0x00000019, 0x00000002, 0x00000003, 0x0005008e, 0x00000007, 0x00000022, 0x00000021,
    0x0000001e, 0x00050081, 0x00000007, 0x00000023, 0x0000001b, 0x00000022, 0x00050041, 0x00000025,
    0x00000026, 0x00000014, 0x00000024, 0x0004003d, 0x00000007, 0x00000027, 0x00000026, 0x00050081,
    0x00000007, 0x00000028, 0x00000023, 0x00000027, 0x0004003d, 0x0000002c, 0x0000002f, 0x0000002e,
    0x00070058, 0x00000011, 0x00000032, 0x0000002f, 0x00000028, 0x00000002, 0x00000031, 0x0003003e,
    0x0000002a, 0x00000032, 0x000100fd, 0x00010038,
];

#[cfg(test)]
mod tests {
    use super::{FRAG_WORDS, Rotation, VERT_WORDS};
    use exact_gpu_device::Size;
    use std::collections::BTreeMap;

    #[derive(Clone, Debug)]
    enum Val {
        Int(i32),
        Float(f32),
        Vec2([f32; 2]),
        Vec4([f32; 4]),
    }

    impl Val {
        fn as_int(&self) -> i32 {
            match *self {
                Self::Int(v) => v,
                _ => panic!("expected int, got {self:?}"),
            }
        }
        fn as_f32(&self) -> f32 {
            match *self {
                Self::Float(v) => v,
                _ => panic!("expected f32, got {self:?}"),
            }
        }
        fn as_vec2(&self) -> [f32; 2] {
            match *self {
                Self::Vec2(v) => v,
                _ => panic!("expected vec2, got {self:?}"),
            }
        }
        fn as_vec4(&self) -> [f32; 4] {
            match *self {
                Self::Vec4(v) => v,
                _ => panic!("expected vec4, got {self:?}"),
            }
        }
    }

    fn decode_instructions(words: &[u32]) -> Vec<(u16, &[u32])> {
        assert!(words.len() >= 5);
        assert_eq!(words[0], 0x0723_0203);
        assert_eq!(words[1], 0x0001_0000);
        let bound = words[3];
        assert!(bound > 0);
        let mut out = Vec::new();
        let mut idx = 5;
        while idx < words.len() {
            let wc = (words[idx] >> 16) as usize;
            let op = (words[idx] & 0xffff) as u16;
            assert!(
                wc >= 1 && idx + wc <= words.len(),
                "bad instruction at {idx}"
            );
            out.push((op, &words[idx + 1..idx + wc]));
            idx += wc;
        }
        assert_eq!(idx, words.len());
        out
    }

    #[test]
    fn quarter_turn_source_coords_stay_in_bounds() {
        let size = Size {
            width: 5,
            height: 3,
        };
        assert_eq!(Rotation::Rotate90.source_coords(0, 0, size), (0, 2));
        assert_eq!(Rotation::Rotate270.source_coords(0, 0, size), (4, 0));
    }

    #[test]
    fn spirv_vertex_shader_emits_covering_fullscreen_triangle() {
        let insns = decode_instructions(VERT_WORDS);
        let expected_uv = [[0.0, 0.0], [2.0, 0.0], [0.0, 2.0]];
        let expected_pos = [
            [-1.0, -1.0, 0.0, 1.0],
            [3.0, -1.0, 0.0, 1.0],
            [-1.0, 3.0, 0.0, 1.0],
        ];
        let mut tri_positions = Vec::new();

        for vid in 0..3i32 {
            let mut ids = BTreeMap::<u32, Val>::new();
            let mut ptrs = BTreeMap::<u32, u32>::new();
            let mut types = BTreeMap::<u32, u16>::new();
            let mut out_uv = None;
            let mut out_pos = None;
            for &(op, args) in &insns {
                match op {
                    21 | 22 => {
                        types.insert(args[0], op);
                    }
                    43 => {
                        let kind = types[&args[0]];
                        let val = if kind == 21 {
                            Val::Int(args[2] as i32)
                        } else {
                            Val::Float(f32::from_bits(args[2]))
                        };
                        ids.insert(args[1], val);
                    }
                    44 => {
                        let a = ids[&args[2]].as_f32();
                        let b = ids[&args[3]].as_f32();
                        ids.insert(args[1], Val::Vec2([a, b]));
                    }
                    61 => {
                        if args[2] == 12 {
                            ids.insert(args[1], Val::Int(vid));
                        }
                    }
                    62 => {
                        if args[0] == 24 {
                            out_uv = Some(ids[&args[1]].as_vec2());
                        } else if ptrs.get(&args[0]) == Some(&29) {
                            out_pos = Some(ids[&args[1]].as_vec4());
                        }
                    }
                    65 => {
                        ptrs.insert(args[1], args[2]);
                    }
                    80 => {
                        if args.len() == 4 {
                            ids.insert(
                                args[1],
                                Val::Vec2([ids[&args[2]].as_f32(), ids[&args[3]].as_f32()]),
                            );
                        } else {
                            ids.insert(
                                args[1],
                                Val::Vec4([
                                    ids[&args[2]].as_f32(),
                                    ids[&args[3]].as_f32(),
                                    ids[&args[4]].as_f32(),
                                    ids[&args[5]].as_f32(),
                                ]),
                            );
                        }
                    }
                    81 => {
                        let v = ids[&args[2]].as_vec2();
                        ids.insert(args[1], Val::Float(v[args[3] as usize]));
                    }
                    111 => {
                        ids.insert(args[1], Val::Float(ids[&args[2]].as_int() as f32));
                    }
                    131 => {
                        let a = ids[&args[2]].as_vec2();
                        let b = ids[&args[3]].as_vec2();
                        ids.insert(args[1], Val::Vec2([a[0] - b[0], a[1] - b[1]]));
                    }
                    142 => {
                        let v = ids[&args[2]].as_vec2();
                        let s = ids[&args[3]].as_f32();
                        ids.insert(args[1], Val::Vec2([v[0] * s, v[1] * s]));
                    }
                    196 => {
                        ids.insert(
                            args[1],
                            Val::Int(ids[&args[2]].as_int() << ids[&args[3]].as_int()),
                        );
                    }
                    199 => {
                        ids.insert(
                            args[1],
                            Val::Int(ids[&args[2]].as_int() & ids[&args[3]].as_int()),
                        );
                    }
                    _ => {}
                }
            }
            assert_eq!(out_uv, Some(expected_uv[vid as usize]));
            assert_eq!(out_pos, Some(expected_pos[vid as usize]));
            tri_positions.push(out_pos.unwrap());
        }

        let area = (tri_positions[1][0] - tri_positions[0][0])
            * (tri_positions[2][1] - tri_positions[0][1])
            - (tri_positions[2][0] - tri_positions[0][0])
                * (tri_positions[1][1] - tri_positions[0][1]);
        assert!(area > 0.0, "triangle must be non-degenerate: {area}");
    }

    #[test]
    fn spirv_fragment_shader_uses_explicit_lod_and_rotates_uvs() {
        let insns = decode_instructions(FRAG_WORDS);
        for &(op, args) in &insns {
            assert_ne!(
                op, 87,
                "OpImageSampleImplicitLod must not be used with explicit Lod"
            );
            if op == 88 {
                assert_eq!(
                    args[4], 0x2,
                    "OpImageSampleExplicitLod must pass Lod operand"
                );
            }
        }
        assert!(
            insns.iter().any(|&(op, _)| op == 88),
            "fragment shader must emit OpImageSampleExplicitLod"
        );

        let uv_test = [0.25f32, 0.75f32];
        for rot in [
            Rotation::Identity,
            Rotation::Rotate90,
            Rotation::Rotate180,
            Rotation::Rotate270,
        ] {
            let push = rot.push_floats();
            let mut ids = BTreeMap::<u32, Val>::new();
            let mut ptrs = BTreeMap::<u32, (u32, Option<i32>)>::new();
            let mut types = BTreeMap::<u32, u16>::new();
            let mut sampled_uv = None;

            for &(op, args) in &insns {
                match op {
                    21 | 22 => {
                        types.insert(args[0], op);
                    }
                    43 => {
                        let kind = types[&args[0]];
                        let val = if kind == 21 {
                            Val::Int(args[2] as i32)
                        } else {
                            Val::Float(f32::from_bits(args[2]))
                        };
                        ids.insert(args[1], val);
                    }
                    65 => {
                        let idx = ids[&args[3]].as_int();
                        ptrs.insert(args[1], (args[2], Some(idx)));
                    }
                    61 => {
                        if let Some(&(base, Some(idx))) = ptrs.get(&args[2]) {
                            match (base, idx) {
                                (11, i) => {
                                    ids.insert(args[1], Val::Float(uv_test[i as usize]));
                                }
                                (20, 0) => {
                                    ids.insert(
                                        args[1],
                                        Val::Vec4([push[0], push[1], push[2], push[3]]),
                                    );
                                }
                                (20, 1) => {
                                    ids.insert(args[1], Val::Vec2([push[4], push[5]]));
                                }
                                _ => {}
                            }
                        }
                    }
                    79 => {
                        let v = ids[&args[2]].as_vec4();
                        ids.insert(
                            args[1],
                            Val::Vec2([v[args[4] as usize], v[args[5] as usize]]),
                        );
                    }
                    129 => {
                        let a = ids[&args[2]].as_vec2();
                        let b = ids[&args[3]].as_vec2();
                        ids.insert(args[1], Val::Vec2([a[0] + b[0], a[1] + b[1]]));
                    }
                    142 => {
                        let v = ids[&args[2]].as_vec2();
                        let s = ids[&args[3]].as_f32();
                        ids.insert(args[1], Val::Vec2([v[0] * s, v[1] * s]));
                    }
                    88 => {
                        assert_eq!(ids[&args[5]].as_f32(), 0.0);
                        sampled_uv = Some(ids[&args[3]].as_vec2());
                    }
                    _ => {}
                }
            }
            let expected = [
                push[0] * uv_test[0] + push[2] * uv_test[1] + push[4],
                push[1] * uv_test[0] + push[3] * uv_test[1] + push[5],
            ];
            assert_eq!(sampled_uv, Some(expected), "{rot:?}");
        }
    }
}
