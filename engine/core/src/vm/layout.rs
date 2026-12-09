//! X3MP v2 appends one length-delimited descriptor per node after the v1 code.
//! Parent indices refer to earlier descriptors and must be mounted before use.
use super::{OpcodeTable, PlanLoader};
use crate::{
    codec::{BinaryCodec, FieldDesc, FieldValue, TypeDesc, WireKind},
    layout_seam::{Constraints, LayoutKind},
    style_ir::{StyleIr, StyleSite},
    CoreFault,
};
use alloc::vec::Vec;

const fn field(id: u16, wire_kind: WireKind, offset: u16, max_len: u32) -> FieldDesc {
    FieldDesc {
        id,
        wire_kind,
        offset,
        max_len,
    }
}
const LAYOUT: TypeDesc = TypeDesc {
    tag: 0x4c59,
    version: 1,
    fields: &[
        field(1, WireKind::Bool, 0, 1),
        field(2, WireKind::U32, 4, 4),
        field(3, WireKind::U32, 8, 4),
        field(4, WireKind::U32, 12, 4),
        field(5, WireKind::Bytes, 16, u32::MAX),
    ],
};
const KINDS: TypeDesc = TypeDesc {
    tag: LAYOUT.tag,
    version: 2,
    fields: &[
        field(1, WireKind::U32, 0, 4),
        LAYOUT.fields[1],
        LAYOUT.fields[2],
        LAYOUT.fields[3],
        LAYOUT.fields[4],
    ],
};
pub struct LayoutDescriptor<'a> {
    pub kind: LayoutKind,
    pub parent: Option<u32>,
    pub space: Constraints,
    pub style: &'a StyleIr,
}
/// Lower a sequence of mounted nodes, interning each distinct text once.
pub struct LayoutProgram<'a> {
    space: Constraints,
    constants: alloc::collections::BTreeMap<&'a str, usize>,
    texts: Vec<&'a str>,
    refs: Vec<usize>,
    nodes: Vec<(LayoutKind, Option<u32>, StyleIr)>,
}
impl<'a> LayoutProgram<'a> {
    pub fn new(space: Constraints) -> Self {
        Self {
            space,
            constants: Default::default(),
            texts: Vec::new(),
            refs: Vec::new(),
            nodes: Vec::new(),
        }
    }
    pub fn push(
        &mut self,
        kind: LayoutKind,
        parent: Option<u32>,
        text: &'a str,
        rules: &[crate::style_ir::StyleRule],
    ) -> Result<(), CoreFault> {
        self.nodes.push((kind, parent, StyleIr::compile(rules)?));
        self.refs
            .push(*self.constants.entry(text).or_insert_with(|| {
                self.texts.push(text);
                self.texts.len() - 1
            }));
        Ok(())
    }
    pub fn compile(self) -> Result<Vec<u8>, CoreFault> {
        let descriptors = self
            .nodes
            .iter()
            .map(|(kind, parent, style)| LayoutDescriptor {
                kind: *kind,
                parent: *parent,
                space: self.space,
                style,
            })
            .collect::<Vec<_>>();
        compile_text_layout(&self.texts, &self.refs, &descriptors)
    }
}

pub(crate) struct NodeLayout {
    pub kind: LayoutKind,
    pub parent: Option<u32>,
    pub space: Constraints,
    pub site: StyleSite,
}
/// Bake a validated v1 mini-plan and its selected typed rule sets into a v2 plan.
pub fn compile_layout_plan(
    v1: &[u8],
    table: &OpcodeTable,
    nodes: &[LayoutDescriptor<'_>],
) -> Result<Vec<u8>, CoreFault> {
    let plan = PlanLoader::load(v1, table)?;
    if v1[4..8] != 1u32.to_le_bytes() || nodes.len() != plan.nodes.len() {
        return Err(CoreFault::InvalidPlan);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(v1.len().checked_add(4).ok_or(CoreFault::OutOfBounds)?)?;
    out.extend_from_slice(v1);
    out[4..8].copy_from_slice(&2u32.to_le_bytes());
    let extended = nodes.iter().any(|n| n.kind as u32 > 1);
    out.extend_from_slice(if extended { b"LAY2" } else { b"LAY1" });
    let codec = BinaryCodec::default();
    for (i, node) in nodes.iter().enumerate() {
        if node
            .parent
            .is_some_and(|p| p as usize >= i || !nodes[p as usize].kind.accepts_child(node.kind))
        {
            return Err(CoreFault::InvalidPlan);
        }
        let style = node.style.encode()?;
        let record = codec.encode(
            if extended { &KINDS } else { &LAYOUT },
            &[
                if extended {
                    FieldValue::U32(node.kind as u32)
                } else {
                    FieldValue::Bool(node.kind == LayoutKind::Text)
                },
                FieldValue::U32(node.parent.unwrap_or(u32::MAX)),
                FieldValue::U32(
                    node.space
                        .width
                        .try_into()
                        .map_err(|_| CoreFault::InvalidPlan)?,
                ),
                FieldValue::U32(
                    node.space
                        .height
                        .try_into()
                        .map_err(|_| CoreFault::InvalidPlan)?,
                ),
                FieldValue::Bytes(&style),
            ],
        )?;
        let len = u32::try_from(record.len()).map_err(|_| CoreFault::OutOfBounds)?;
        out.try_reserve(record.len().checked_add(4).ok_or(CoreFault::OutOfBounds)?)?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&record);
    }
    Ok(out)
}
struct BorrowedNode<'a> {
    kind: LayoutKind,
    parent: Option<u32>,
    space: Constraints,
    style: &'a [u8],
}
fn record<'a>(
    input: &mut &'a [u8],
    i: usize,
    desc: &'static TypeDesc,
) -> Result<BorrowedNode<'a>, CoreFault> {
    use FieldValue::*;
    let (length, rest) = input
        .split_at_checked(4)
        .ok_or(CoreFault::MalformedRecord)?;
    let n = u32::from_le_bytes(length.try_into().map_err(|_| CoreFault::MalformedRecord)?) as usize;
    let (bytes, tail) = rest.split_at_checked(n).ok_or(CoreFault::MalformedRecord)?;
    let view = BinaryCodec::validate(desc, bytes)?;
    let mut f = view.fields();
    let (Some(tag), Some(U32(p)), Some(U32(w)), Some(U32(h)), Some(Bytes(style))) =
        (f.next(), f.next(), f.next(), f.next(), f.next())
    else {
        return Err(CoreFault::MalformedRecord);
    };
    let parent = (p != u32::MAX).then_some(p);
    if parent.is_some_and(|p| p as usize >= i) {
        return Err(CoreFault::InvalidPlan);
    }
    let space = Constraints::new(
        i32::try_from(w).map_err(|_| CoreFault::InvalidPlan)?,
        i32::try_from(h).map_err(|_| CoreFault::InvalidPlan)?,
    );
    *input = tail;
    Ok(BorrowedNode {
        kind: match tag {
            Bool(text) => LayoutKind::wire(u32::from(text)),
            U32(code) => LayoutKind::wire(code),
            _ => None,
        }
        .ok_or(CoreFault::InvalidPlan)?,
        parent,
        space,
        style,
    })
}
pub(super) fn load(input: &[u8], count: usize) -> Result<Vec<NodeLayout>, CoreFault> {
    let (prefix, mut input) = input.split_at_checked(4).ok_or(CoreFault::InvalidPlan)?;
    let desc = match prefix {
        b"LAY1" => &LAYOUT,
        b"LAY2" => &KINDS,
        _ => return Err(CoreFault::InvalidPlan),
    };
    let mut probe = input;
    for i in 0..count {
        StyleIr::validate(record(&mut probe, i, desc)?.style)?;
    }
    if !probe.is_empty() {
        return Err(CoreFault::MalformedRecord);
    }
    let mut nodes: Vec<NodeLayout> = Vec::new();
    nodes.try_reserve_exact(count)?;
    for i in 0..count {
        let n = record(&mut input, i, desc)?;
        if n.parent
            .is_some_and(|p| !nodes[p as usize].kind.accepts_child(n.kind))
        {
            return Err(CoreFault::InvalidPlan);
        }
        nodes.push(NodeLayout {
            kind: n.kind,
            parent: n.parent,
            space: n.space,
            site: StyleSite::new(StyleIr::decode(n.style)?),
        });
    }
    Ok(nodes)
}

/// Encode mounted text constants and layout descriptors into a validated mini-plan.
pub fn compile_text_layout(
    texts: &[&str],
    constants: &[usize],
    nodes: &[LayoutDescriptor<'_>],
) -> Result<Vec<u8>, CoreFault> {
    fn word(n: usize) -> Result<[u8; 4], CoreFault> {
        Ok(u32::try_from(n)
            .map_err(|_| CoreFault::OutOfBounds)?
            .to_le_bytes())
    }
    if constants.len() != nodes.len() {
        return Err(CoreFault::InvalidPlan);
    }
    let pool = texts
        .iter()
        .try_fold(0usize, |n, text| n.checked_add(5)?.checked_add(text.len()))
        .ok_or(CoreFault::OutOfBounds)?;
    let code = nodes.len().checked_mul(10).ok_or(CoreFault::OutOfBounds)?;
    let header = [word(1)?, word(pool)?, word(nodes.len())?, word(code)?];
    let total = [20, pool, nodes.len(), code]
        .into_iter()
        .try_fold(0usize, usize::checked_add)
        .ok_or(CoreFault::OutOfBounds)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(total)?;
    bytes.extend(b"X3MP");
    for n in header {
        bytes.extend(n);
    }
    for text in texts {
        bytes.push(1);
        bytes.extend(word(text.len())?);
        bytes.extend(text.as_bytes());
    }
    bytes.resize(bytes.len() + nodes.len(), 1);
    for (index, &constant) in constants.iter().enumerate() {
        bytes.push(0);
        bytes.extend(word(constant)?);
        bytes.push(1);
        bytes.extend(word(index)?);
    }
    compile_layout_plan(&bytes, &super::text_opcode_table(), nodes)
}
