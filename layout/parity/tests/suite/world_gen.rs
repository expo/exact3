//! Generated layout worlds (moved from legacy `kernel/tests/it/layout_equality.rs`).
use super::{compare, Comparison, Op, ProofCounts};
use exact_kernel_style::{
    AlignItems, Dimension, Display, FlexDirection, JustifyContent, NodeType, Overflow,
    PositionType, PropId, StyleId, StyleProps,
};

struct Rng(u64, u64, Option<u64>);
impl Rng {
    fn new(seed: u64, mode: Comparison) -> Self {
        Rng(
            seed,
            seed ^ 0x9e37_79b9_7f4a_7c15 | 1,
            (mode == Comparison::Baseline).then_some(seed ^ 0x1165_9e37_79b9 | 1),
        )
    }
    fn baseline(&mut self) -> bool {
        let Some(x) = self.2.as_mut() else {
            return false;
        };
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *x % 4 == 0
    }
    fn side(&mut self, n: u64) -> u64 {
        let mut x = self.1;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.1 = x;
        x % n
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, one_in: u64) -> bool {
        self.below(one_in) == 0
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}
const WORDS: [&str; 8] = [
    "train",
    "Caltrain",
    "San Jose",
    "departs",
    "10:42",
    "platform 2",
    "northbound",
    "delayed by 4 minutes",
];
fn random_style(rng: &mut Rng, node_type: NodeType) -> Box<StyleProps> {
    let mut s = StyleProps::default();
    let dim = |rng: &mut Rng| match rng.below(4) {
        0 => Dimension::Auto,
        1 => Dimension::Points(rng.below(200) as f32),
        2 => Dimension::Percent(rng.below(100) as f32),
        _ => Dimension::Points(rng.below(50) as f32 + 0.5),
    };
    if rng.chance(2) {
        s.width = dim(rng);
        s.mask.set(StyleId::Width);
    }
    if rng.chance(2) {
        s.height = dim(rng);
        s.mask.set(StyleId::Height);
    }
    if rng.chance(3) {
        s.padding_left = Dimension::Points(rng.below(12) as f32);
        s.mask.set(StyleId::PaddingLeft);
        s.padding_top = Dimension::Points(rng.below(12) as f32);
        s.mask.set(StyleId::PaddingTop);
    }
    if rng.chance(3) {
        s.margin_top = dim(rng);
        s.mask.set(StyleId::MarginTop);
    }
    if rng.chance(3) {
        s.flex_direction = *rng.pick(&[
            FlexDirection::Row,
            FlexDirection::Column,
            FlexDirection::RowReverse,
        ]);
        s.mask.set(StyleId::FlexDirection);
    }
    if rng.chance(3) {
        s.flex_grow = rng.below(3) as f32;
        s.mask.set(StyleId::FlexGrow);
    }
    if rng.chance(4) {
        s.flex_shrink = 1.0;
        s.mask.set(StyleId::FlexShrink);
    }
    if rng.chance(4) {
        s.justify_content = *rng.pick(&[
            JustifyContent::Center,
            JustifyContent::SpaceBetween,
            JustifyContent::FlexEnd,
        ]);
        s.mask.set(StyleId::JustifyContent);
    }
    if rng.chance(4) {
        s.align_items = *rng.pick(&[
            AlignItems::Center,
            AlignItems::FlexStart,
            AlignItems::Stretch,
        ]);
        s.mask.set(StyleId::AlignItems);
    }
    if rng.chance(6) {
        s.position_type = PositionType::Absolute;
        s.mask.set(StyleId::PositionType);
        s.left = Dimension::Points(rng.below(30) as f32);
        s.mask.set(StyleId::Left);
        s.top = Dimension::Points(rng.below(30) as f32);
        s.mask.set(StyleId::Top);
        match rng.side(6) {
            0 => s.left = Dimension::Auto,
            1 => s.top = Dimension::Auto,
            2 => (s.left, s.top) = (Dimension::Auto, Dimension::Auto),
            3 => {
                (s.right, s.left) = (s.left.clone(), Dimension::Auto);
                s.mask.set(StyleId::Right);
            }
            4 => {
                (s.bottom, s.top) = (s.top.clone(), Dimension::Auto);
                s.mask.set(StyleId::Bottom);
            }
            _ => {}
        }
    } else if rng.side(3) == 0 {
        s.position_type = PositionType::Relative;
        s.mask.set(StyleId::PositionType);
    } else if rng.side(4) == 0 {
        s.position_type = PositionType::Static;
        s.mask.set(StyleId::PositionType);
    }
    if rng.side(12) == 0 {
        s.display = Display::None;
        s.mask.set(StyleId::Display);
    }
    if rng.chance(4) {
        s.row_gap = rng.below(8) as f32;
        s.mask.set(StyleId::RowGap);
    }
    if rng.chance(5) {
        s.max_width = Dimension::Points(rng.below(150) as f32 + 20.0);
        s.mask.set(StyleId::MaxWidth);
    }
    if rng.chance(5) {
        s.border_width_left = rng.below(4) as f32;
        s.mask.set(StyleId::BorderWidthLeft);
        s.border_style_left = exact_kernel_style::BorderStyle::Solid;
        s.mask.set(StyleId::BorderStyleLeft);
    }
    if rng.chance(2) {
        s.display = Display::Flex;
        s.mask.set(StyleId::Display);
    }
    if node_type != NodeType::Text && rng.chance(3) {
        s.overflow_y = *rng.pick(&[Overflow::Hidden, Overflow::Scroll]);
        s.mask.set(StyleId::OverflowY);
    }
    if node_type != NodeType::Text && rng.side(5) == 0 {
        if rng.side(3) != 1 {
            s.column_count = 1 + rng.side(3) as u16;
            s.mask.set(StyleId::ColumnCount);
        }
        if rng.side(3) != 0 {
            s.rare.column_width = Dimension::Points(40.0 + rng.side(80) as f32);
            s.mask.set(StyleId::ColumnWidth);
        }
        if rng.side(2) == 0 {
            s.column_fill = exact_kernel_style::ColumnFill::Auto;
            s.mask.set(StyleId::ColumnFill);
        }
        if rng.side(3) == 0 {
            s.column_gap = rng.side(12) as f32;
            s.mask.set(StyleId::ColumnGap);
        }
    }
    if rng.side(6) == 0 {
        s.break_before = *rng.pick(&[
            exact_kernel_style::BreakBetween::Column,
            exact_kernel_style::BreakBetween::Avoid,
        ]);
        s.mask.set(StyleId::BreakBefore);
    }
    if rng.side(8) == 0 {
        s.break_inside = exact_kernel_style::BreakInside::Avoid;
        s.mask.set(StyleId::BreakInside);
    }
    if node_type == NodeType::Text && rng.side(3) == 0 {
        s.widows = 1 + rng.side(3) as u16;
        s.orphans = 1 + rng.side(3) as u16;
        s.mask.set(StyleId::Widows);
        s.mask.set(StyleId::Orphans);
    }
    if node_type == NodeType::Text {
        s.font_size = *rng.pick(&[10.0, 12.0, 16.0, 20.0]);
        s.mask.set(StyleId::FontSize);
        if rng.chance(3) {
            s.line_clamp = rng.below(3) as u32;
            s.mask.set(StyleId::LineClamp);
        }
    }
    if rng.baseline() {
        s.align_items = AlignItems::Baseline;
        s.mask.set(StyleId::AlignItems);
    }
    Box::new(s)
}
pub(super) struct World {
    rng: Rng,
    next_id: u32,
    #[doc = " (id, type) of every live node."]
    live: Vec<(u32, NodeType)>,
    #[doc = " parent → children, mirrored so batches stay valid."]
    children: Vec<(u32, Vec<u32>)>,
    pub(super) log: Vec<Vec<Op>>,
    #[doc = " Nodes mutations mostly leave alone (the panes' ancestors and panes)."]
    fixed: Vec<u32>,
}
impl World {
    fn children_of(&self, id: u32) -> Vec<u32> {
        self.children
            .iter()
            .find(|(p, _)| *p == id)
            .map(|(_, c)| c.clone())
            .unwrap_or_default()
    }
    fn set_children(&mut self, id: u32, kids: Vec<u32>) {
        match self.children.iter_mut().find(|(p, _)| *p == id) {
            Some(entry) => entry.1 = kids,
            None => self.children.push((id, kids)),
        }
    }
    #[doc = " Whether to leave a fixed node alone this time (nine times in ten)."]
    fn spared(&mut self, id: u32) -> bool {
        self.fixed.contains(&id) && self.rng.below(10) != 0
    }
    fn containers(&self) -> Vec<u32> {
        self.live
            .iter()
            .filter(|(_, t)| {
                matches!(
                    t,
                    NodeType::View | NodeType::ScrollView | NodeType::Pressable
                )
            })
            .map(|(id, _)| *id)
            .collect()
    }
    fn create(&mut self, ops: &mut Vec<Op>, node_type: NodeType) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        ops.push(Op::CreateView { id, node_type });
        ops.push(Op::SetStyle {
            id,
            patch: random_style(&mut self.rng, node_type),
        });
        if node_type == NodeType::Text {
            ops.push(Op::SetProp {
                id,
                prop: PropId::Text,
                value: (*self.rng.pick(&WORDS)).into(),
            });
        }
        self.live.push((id, node_type));
        id
    }
    fn attach(&mut self, ops: &mut Vec<Op>, parent: u32, child: u32) {
        let mut kids = self.children_of(parent);
        let at = self.rng.below(kids.len() as u64 + 1) as usize;
        kids.insert(at, child);
        self.set_children(parent, kids.clone());
        ops.push(Op::SetChildren {
            id: parent,
            children: kids,
        });
    }
    fn destroy(&mut self, ops: &mut Vec<Op>, id: u32) {
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            stack.extend(self.children_of(n));
            self.live.retain(|(l, _)| *l != n);
            self.children.retain(|(p, _)| *p != n);
        }
        for entry in self.children.iter_mut() {
            entry.1.retain(|c| *c != id);
        }
        ops.push(Op::DestroyView { id });
    }
    fn initial(&mut self) -> Vec<Op> {
        let mut ops = Vec::new();
        let root = self.create(&mut ops, NodeType::View);
        ops.push(Op::SetStyle {
            id: root,
            patch: {
                let mut s = StyleProps::default();
                s.width = Dimension::Points(320.0);
                s.mask.set(StyleId::Width);
                s.height = Dimension::Points(480.0);
                s.mask.set(StyleId::Height);
                Box::new(s)
            },
        });
        ops.push(Op::AttachRoot { id: root });
        for _ in 0..24 {
            let parent = *self.rng.pick(&self.containers());
            let node_type = *self.rng.pick(&[
                NodeType::View,
                NodeType::View,
                NodeType::Text,
                NodeType::ScrollView,
                NodeType::Pressable,
                NodeType::Image,
            ]);
            let child = self.create(&mut ops, node_type);
            self.attach(&mut ops, parent, child);
        }
        self.log.push(ops.clone());
        ops
    }
    pub(super) fn mutate(&mut self) -> Vec<Op> {
        let mut ops = Vec::new();
        for _ in 0..(1 + self.rng.below(4)) {
            match self.rng.below(6) {
                0 | 1 => {
                    let (id, node_type) = *self.rng.pick(&self.live);
                    if self.spared(id) {
                        continue;
                    }
                    ops.push(Op::SetStyle {
                        id,
                        patch: random_style(&mut self.rng, node_type),
                    });
                }
                2 => {
                    let texts: Vec<u32> = self
                        .live
                        .iter()
                        .filter(|(_, t)| *t == NodeType::Text)
                        .map(|(id, _)| *id)
                        .collect();
                    if let Some(id) = texts.first().copied().map(|_| *self.rng.pick(&texts)) {
                        ops.push(Op::SetProp {
                            id,
                            prop: PropId::Text,
                            value: (*self.rng.pick(&WORDS)).into(),
                        });
                    }
                }
                3 => {
                    let parent = *self.rng.pick(&self.containers());
                    if self.spared(parent) {
                        continue;
                    }
                    let node_type = *self.rng.pick(&[NodeType::View, NodeType::Text]);
                    let child = self.create(&mut ops, node_type);
                    self.attach(&mut ops, parent, child);
                }
                4 => {
                    let candidates: Vec<u32> = self
                        .live
                        .iter()
                        .map(|(id, _)| *id)
                        .filter(|id| *id != 1)
                        .collect();
                    if !candidates.is_empty() {
                        let id = *self.rng.pick(&candidates);
                        if self.spared(id) {
                            continue;
                        }
                        self.destroy(&mut ops, id);
                    }
                }
                _ => {
                    let candidates: Vec<u32> = self
                        .live
                        .iter()
                        .map(|(id, _)| *id)
                        .filter(|id| *id != 1)
                        .collect();
                    if candidates.is_empty() {
                        continue;
                    }
                    let child = *self.rng.pick(&candidates);
                    if self.spared(child) {
                        continue;
                    }
                    let mut descendants = vec![child];
                    let mut stack = vec![child];
                    while let Some(n) = stack.pop() {
                        for c in self.children_of(n) {
                            descendants.push(c);
                            stack.push(c);
                        }
                    }
                    let targets: Vec<u32> = self
                        .containers()
                        .into_iter()
                        .filter(|c| !descendants.contains(c))
                        .collect();
                    if targets.is_empty() {
                        continue;
                    }
                    let parent = *self.rng.pick(&targets);
                    let old_parent = self
                        .children
                        .iter()
                        .find(|(_, c)| c.contains(&child))
                        .map(|(p, _)| *p);
                    if let Some(old) = old_parent {
                        if old == parent {
                            continue;
                        }
                        let kids: Vec<u32> = self
                            .children_of(old)
                            .into_iter()
                            .filter(|c| *c != child)
                            .collect();
                        self.set_children(old, kids.clone());
                        ops.push(Op::SetChildren {
                            id: old,
                            children: kids,
                        });
                    }
                    self.attach(&mut ops, parent, child);
                }
            }
        }
        self.log.push(ops.clone());
        ops
    }
}
pub(super) fn run_random(seed: u64, rounds: usize, mode: Comparison) -> ProofCounts {
    let mut world = World {
        rng: Rng::new(seed, mode),
        next_id: 1,
        live: Vec::new(),
        children: Vec::new(),
        log: Vec::new(),
        fixed: Vec::new(),
    };
    let first = world.initial();
    compare("random", seed, rounds, world, first, mode)
}
pub(super) fn run_panes_counted(seed: u64, rounds: usize, mode: Comparison) -> ProofCounts {
    let mut world = World {
        rng: Rng::new(seed, mode),
        next_id: 1,
        live: Vec::new(),
        children: Vec::new(),
        log: Vec::new(),
        fixed: Vec::new(),
    };
    let mut ops = Vec::new();
    let root = world.create(&mut ops, NodeType::View);
    let mut s = StyleProps::default();
    s.width = Dimension::Points(320.0);
    s.height = Dimension::Points(480.0);
    s.display = Display::Flex;
    s.flex_direction = FlexDirection::Column;
    for id in [
        StyleId::Width,
        StyleId::Height,
        StyleId::Display,
        StyleId::FlexDirection,
    ] {
        s.mask.set(id);
    }
    ops.push(Op::SetStyle {
        id: root,
        patch: Box::new(s),
    });
    ops.push(Op::AttachRoot { id: root });
    let header = world.create(&mut ops, NodeType::Text);
    let mut panes = vec![header];
    for _ in 0..3 {
        let pane = world.create(&mut ops, NodeType::ScrollView);
        let mut s = StyleProps::default();
        match world.rng.below(4) {
            0 => {
                s.flex_grow = 1.0;
                s.flex_basis = Dimension::Percent(0.0);
                s.min_height = Dimension::Points(0.0);
                s.mask.set(StyleId::FlexGrow);
                s.mask.set(StyleId::FlexBasis);
                s.mask.set(StyleId::MinHeight);
            }
            1 => {
                s.height = Dimension::Points(world.rng.below(200) as f32);
                s.mask.set(StyleId::Height);
            }
            2 => {
                s.width = Dimension::Percent(world.rng.below(100) as f32);
                s.mask.set(StyleId::Width);
            }
            _ => {}
        }
        if world.rng.chance(2) {
            s.display = Display::Flex;
            s.mask.set(StyleId::Display);
        }
        ops.push(Op::SetStyle {
            id: pane,
            patch: Box::new(s),
        });
        panes.push(pane);
    }
    let at = world.rng.below(4) as usize;
    panes.swap(0, at);
    world.set_children(root, panes.clone());
    ops.push(Op::SetChildren {
        id: root,
        children: panes.clone(),
    });
    world.fixed = std::iter::once(root).chain(panes).collect();
    for _ in 0..24 {
        let parent = *world.rng.pick(&world.containers()[1..]);
        let node_type = *world
            .rng
            .pick(&[NodeType::View, NodeType::View, NodeType::Text]);
        let child = world.create(&mut ops, node_type);
        world.attach(&mut ops, parent, child);
    }
    world.log.push(ops.clone());
    compare("panes", seed, rounds, world, ops, mode)
}
pub(super) fn run_multicol_counted(seed: u64, mode: Comparison) -> ProofCounts {
    let (world, first) = multicol_world(seed, mode);
    compare("multicol", seed, 30, world, first, mode)
}
fn multicol_world(seed: u64, mode: Comparison) -> (World, Vec<Op>) {
    let mut world = World {
        rng: Rng::new(seed, mode),
        next_id: 1,
        live: Vec::new(),
        children: Vec::new(),
        log: Vec::new(),
        fixed: Vec::new(),
    };
    let mut first = world.initial();
    let mut s = StyleProps::default();
    s.display = exact_kernel_style::Display::Block;
    s.column_count = 2 + world.rng.side(2) as u16;
    s.column_gap = 8.0;
    for row in [StyleId::Display, StyleId::ColumnCount, StyleId::ColumnGap] {
        s.mask.set(row);
    }
    match world.rng.side(3) {
        0 => {
            s.height = Dimension::Auto;
            s.mask.set(StyleId::Height);
        }
        1 => {
            s.column_fill = exact_kernel_style::ColumnFill::Auto;
            s.mask.set(StyleId::ColumnFill);
        }
        _ => {}
    }
    let patch = vec![Op::SetStyle {
        id: 1,
        patch: Box::new(s),
    }];
    first.extend(patch.clone());
    world.log.last_mut().unwrap().extend(patch);
    (world, first)
}
