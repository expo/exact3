//! Intern and resolve CSS math and environment length expressions (`min()`,
//! `max()`, `clamp()`, `env()`) using `exact_kernel`'s parsed `Dimension` trees.
use exact_core::layout_seam::LayoutDriver;
use exact_core_layout::math::{
    AuthoredPercentage, CalcExpression, CalcFunction, CalcId, CalcOperator, CalcValue, LengthValue,
};
use exact_kernel_style::style::{
    calc::{EnvTerm, Node, Unit},
    Dimension, Env,
};
use std::sync::{LazyLock, Mutex, Once};

static SEGMENTS_LINKED: Once = Once::new();

pub(super) fn link_segments() {
    SEGMENTS_LINKED.call_once(exact_kernel_style::style::link_segments);
}

static TABLE: LazyLock<Mutex<Vec<Dimension>>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub(super) fn intern(dim: Dimension) -> u32 {
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = table.iter().position(|existing| existing == &dim) {
        return (pos + 1) as u32;
    }
    table.push(dim);
    table.len() as u32
}

#[allow(dead_code)]
pub fn dimension(id: u32) -> Option<Dimension> {
    let table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    table.get(id.checked_sub(1)? as usize).cloned()
}

pub fn attach(driver: Box<dyn LayoutDriver>) -> Result<Box<dyn LayoutDriver>, String> {
    exact_core_layout::with_math(driver, resolve)
}

/// Evaluate a dynamically interned CSS math expression directly (exposed for parity tests).
pub fn resolve(
    id: u32,
    safe: [f32; 4],
    vp: [f32; 2],
    signed: bool,
    intern_calc: &mut dyn FnMut(CalcValue) -> CalcId,
) -> Option<LengthValue> {
    let dim = {
        let table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
        table.get(id.checked_sub(1)? as usize)?.clone()
    };
    let mut env = Env::new(safe[0], safe[1], safe[2], safe[3]);
    env.viewport_width = vp[0];
    env.viewport_height = vp[1];
    eval_dimension(&dim, &env, signed, intern_calc)
}

#[allow(dead_code)]
pub fn driver_all() -> Box<dyn LayoutDriver> {
    attach(exact_core_layout::driver_all_without_inline())
        .expect("CoreLayoutDriver accepts math resolver")
}

#[allow(dead_code)]
pub fn driver_terminal() -> Box<dyn LayoutDriver> {
    attach(exact_core_layout::driver_terminal()).expect("CoreLayoutDriver accepts math resolver")
}

/// Lower a `Dimension` into `#![no_std]` `exact_core_layout::math::MathOp` entries.
/// Returns the root index inside `ops`, or `None` if the expression cannot be represented
/// statically (e.g. `env()` with fallback text, viewport segments, or title-bar overlays).
#[allow(dead_code)]
fn lower_viewport_unit(
    u: exact_kernel_style::style::ViewportUnit,
) -> exact_core_layout::math::ViewportAxis {
    use exact_core_layout::math::ViewportAxis as A;
    use exact_kernel_style::style::ViewportUnit as V;
    match u {
        V::Vw | V::Svw | V::Lvw | V::Dvw => A::Width,
        V::Vh | V::Svh | V::Lvh | V::Dvh => A::Height,
        V::Vmin => A::Min,
        V::Vmax => A::Max,
    }
}

#[allow(dead_code)]
fn lower_node(node: &Node, ops: &mut Vec<exact_core_layout::math::MathOp>) -> Option<u16> {
    use exact_core_layout::math::MathOp as Op;
    let push = |ops: &mut Vec<Op>, op: Op| -> Option<u16> {
        let idx = u16::try_from(ops.len()).ok()?;
        ops.push(op);
        Some(idx)
    };
    match node {
        Node::Value(v, Unit::Px) => push(ops, Op::Px(*v)),
        Node::Value(v, Unit::Percent) => push(ops, Op::PercentF64(*v)),
        Node::Value(v, Unit::Number) => push(ops, Op::Number(*v)),
        Node::Value(v, Unit::Viewport(u)) => {
            push(ops, Op::ViewportF64(lower_viewport_unit(*u), *v))
        }
        Node::Value(v, Unit::Rem) => push(ops, Op::Rem(*v)),
        Node::Env(EnvTerm::Inset(edge)) | Node::Env(EnvTerm::Local(edge)) => {
            push(ops, Op::EnvInset(*edge as u8))
        }
        Node::Env(EnvTerm::Region(..) | EnvTerm::Segment(..) | EnvTerm::TitleBar(..)) => None,
        Node::Negate(inner) => {
            let child = lower_node(inner, ops)?;
            push(ops, Op::Negate(child))
        }
        Node::Invert(inner) => {
            let child = lower_node(inner, ops)?;
            push(ops, Op::Invert(child))
        }
        Node::Sum(children)
        | Node::Product(children)
        | Node::Min(children)
        | Node::Max(children) => {
            if children.is_empty() {
                return None;
            }
            let len = u16::try_from(children.len()).ok()?;
            let mut lowered = Vec::with_capacity(children.len());
            for child in children {
                let mut child_ops = Vec::new();
                let child_root = lower_node(child, &mut child_ops)?;
                lowered.push((child_ops, child_root));
            }
            // Reserve contiguous child slots in `ops`, then emit subtrees.
            // Each child's root op goes directly into the contiguous slice `[start..start+len]`,
            // while any nested descendants are emitted beforehand so all child indices are valid.
            let mut direct_ops = Vec::with_capacity(children.len());
            for (sub_ops, sub_root) in lowered {
                let root_op = emit_sub_into(ops, &sub_ops, sub_root)?;
                direct_ops.push(root_op);
            }
            let start = u16::try_from(ops.len()).ok()?;
            ops.extend(direct_ops);
            let op = match node {
                Node::Sum(_) => Op::Sum(start, len),
                Node::Product(_) => Op::Product(start, len),
                Node::Min(_) => Op::Min(start, len),
                Node::Max(_) => Op::Max(start, len),
                _ => unreachable!(),
            };
            push(ops, op)
        }
        Node::Clamp(c) => {
            let val = lower_node(c[1].as_ref()?, ops)?;
            let lo = match c[0].as_ref() {
                Some(n) => lower_node(n, ops)?,
                None => u16::MAX,
            };
            let hi = match c[2].as_ref() {
                Some(n) => lower_node(n, ops)?,
                None => u16::MAX,
            };
            push(ops, Op::Clamp(lo, val, hi))
        }
    }
}

/// Copy a child subtree rooted at `sub_root` in `sub_ops` into `ops`, returning the
/// relocated root `MathOp` (without pushing the root itself so callers can place
/// sibling roots contiguously).
#[allow(dead_code)]
fn emit_sub_into(
    ops: &mut Vec<exact_core_layout::math::MathOp>,
    sub_ops: &[exact_core_layout::math::MathOp],
    sub_root: u16,
) -> Option<exact_core_layout::math::MathOp> {
    use exact_core_layout::math::MathOp as Op;
    let op = *sub_ops.get(usize::from(sub_root))?;
    match op {
        Op::Auto
        | Op::Points(_)
        | Op::Percent(_)
        | Op::Number(_)
        | Op::Calc(..)
        | Op::Env(..)
        | Op::Viewport(..)
        | Op::Rem(_)
        | Op::Px(_)
        | Op::PercentF64(_)
        | Op::ViewportF64(..)
        | Op::EnvInset(_) => Some(op),
        Op::Negate(c) => {
            let child = emit_sub_into(ops, sub_ops, c)?;
            let idx = u16::try_from(ops.len()).ok()?;
            ops.push(child);
            Some(Op::Negate(idx))
        }
        Op::Invert(c) => {
            let child = emit_sub_into(ops, sub_ops, c)?;
            let idx = u16::try_from(ops.len()).ok()?;
            ops.push(child);
            Some(Op::Invert(idx))
        }
        Op::Sum(start, len)
        | Op::Product(start, len)
        | Op::Min(start, len)
        | Op::Max(start, len) => {
            let mut relocated = Vec::with_capacity(usize::from(len));
            for i in start..start.checked_add(len)? {
                relocated.push(emit_sub_into(ops, sub_ops, i)?);
            }
            let new_start = u16::try_from(ops.len()).ok()?;
            ops.extend(relocated);
            Some(match op {
                Op::Sum(..) => Op::Sum(new_start, len),
                Op::Product(..) => Op::Product(new_start, len),
                Op::Min(..) => Op::Min(new_start, len),
                Op::Max(..) => Op::Max(new_start, len),
                _ => unreachable!(),
            })
        }
        Op::Clamp(lo, val, hi) => {
            let new_val_op = emit_sub_into(ops, sub_ops, val)?;
            let new_val = u16::try_from(ops.len()).ok()?;
            ops.push(new_val_op);
            let new_lo = if lo == u16::MAX {
                u16::MAX
            } else {
                let lo_op = emit_sub_into(ops, sub_ops, lo)?;
                let idx = u16::try_from(ops.len()).ok()?;
                ops.push(lo_op);
                idx
            };
            let new_hi = if hi == u16::MAX {
                u16::MAX
            } else {
                let hi_op = emit_sub_into(ops, sub_ops, hi)?;
                let idx = u16::try_from(ops.len()).ok()?;
                ops.push(hi_op);
                idx
            };
            Some(Op::Clamp(new_lo, new_val, new_hi))
        }
    }
}

/// Lower a `Dimension` into `ops`, returning its root index, or `None` when not representable.
#[allow(dead_code)]
pub fn lower_dimension(
    dim: &Dimension,
    ops: &mut Vec<exact_core_layout::math::MathOp>,
) -> Option<u16> {
    use exact_core_layout::math::MathOp as Op;
    let push = |ops: &mut Vec<Op>, op: Op| -> Option<u16> {
        let idx = u16::try_from(ops.len()).ok()?;
        ops.push(op);
        Some(idx)
    };
    match dim {
        Dimension::Auto => push(ops, Op::Auto),
        Dimension::Points(v) => push(ops, Op::Points(*v)),
        Dimension::Percent(p) => push(ops, Op::Percent(*p)),
        Dimension::Calc(p, v) => push(ops, Op::Calc(*p, *v)),
        Dimension::Env(edge, plus) => push(ops, Op::Env(*edge as u8, *plus)),
        Dimension::Viewport(unit, n) => push(ops, Op::Viewport(lower_viewport_unit(*unit), *n)),
        Dimension::Compare(comp) => lower_node(comp.node()?, ops),
        Dimension::Region(..) | Dimension::Segment(..) => None,
    }
}

/// Format one `MathOp` as a valid Rust expression assuming `exact_core_layout::math::{MathOp::*, ViewportAxis::*}` are in scope.
#[allow(dead_code)]
pub(crate) fn format_op(op: exact_core_layout::math::MathOp) -> String {
    use exact_core_layout::math::{MathOp as Op, ViewportAxis as A};
    let axis = |a: A| match a {
        A::Width => "Width",
        A::Height => "Height",
        A::Min => "Min",
        A::Max => "Max",
    };
    let f32_lit = |v: f32| format!("f32::from_bits(0x{:08x})", v.to_bits());
    let f64_lit = |v: f64| format!("f64::from_bits(0x{:016x})", v.to_bits());
    match op {
        Op::Auto => "Auto".into(),
        Op::Points(v) => format!("Points({})", f32_lit(v)),
        Op::Percent(v) => format!("Percent({})", f32_lit(v)),
        Op::Number(v) => format!("Number({})", f64_lit(v)),
        Op::Calc(p, v) => format!("Calc({}, {})", f32_lit(p), f32_lit(v)),
        Op::Env(e, v) => format!("Env({e}, {})", f32_lit(v)),
        Op::Viewport(a, v) => format!("Viewport({}, {})", axis(a), f32_lit(v)),
        Op::Rem(v) => format!("Rem({})", f64_lit(v)),
        Op::Px(v) => format!("Px({})", f64_lit(v)),
        Op::PercentF64(v) => format!("PercentF64({})", f64_lit(v)),
        Op::ViewportF64(a, v) => format!("ViewportF64({}, {})", axis(a), f64_lit(v)),
        Op::EnvInset(e) => format!("EnvInset({e})"),
        Op::Sum(s, l) => format!("Sum({s}, {l})"),
        Op::Product(s, l) => format!("Product({s}, {l})"),
        Op::Negate(i) => format!("Negate({i})"),
        Op::Invert(i) => format!("Invert({i})"),
        Op::Min(s, l) => format!("Min({s}, {l})"),
        Op::Max(s, l) => format!("Max({s}, {l})"),
        Op::Clamp(lo, val, hi) => format!("Clamp({lo}, {val}, {hi})"),
    }
}

/// Build an immutable `#![no_std]` `MathTable` representation for a sequence of
/// interned `StyleValue::Math(id)` values, returning `(roots, ops)`.
#[allow(dead_code)]
pub fn build_table(ids: &[u32]) -> Option<(Vec<u16>, Vec<exact_core_layout::math::MathOp>)> {
    let mut roots = Vec::with_capacity(ids.len());
    let mut ops = Vec::new();
    for &id in ids {
        let dim = dimension(id)?;
        let root = lower_dimension(&dim, &mut ops)?;
        roots.push(root);
    }
    Some((roots, ops))
}

fn clamp_px(v: f32, signed: bool) -> Option<LengthValue> {
    if !v.is_finite() {
        return None;
    }
    Some(LengthValue::Px(if signed { v } else { v.max(0.0) }))
}

fn eval_dimension(
    dim: &Dimension,
    env: &Env,
    signed: bool,
    intern_calc: &mut dyn FnMut(CalcValue) -> CalcId,
) -> Option<LengthValue> {
    match dim {
        Dimension::Auto => Some(LengthValue::Auto),
        Dimension::Points(v) => clamp_px(*v, signed),
        Dimension::Percent(p) => {
            let bp = (f64::from(*p) * 100.0).round() as i32;
            if (f64::from(bp) / 100.0) as f32 == *p {
                Some(LengthValue::AuthoredPercent(
                    AuthoredPercentage::from_basis_points(bp),
                ))
            } else {
                Some(LengthValue::Percent(*p / 100.0))
            }
        }
        Dimension::Calc(p, v) => {
            let expr = CalcExpression {
                px: f64::from(*v),
                fraction: f64::from(*p) / 100.0,
                percent: AuthoredPercentage::from_basis_points(0),
            };
            let val = if signed {
                CalcValue::Linear(expr)
            } else {
                CalcValue::compare(
                    CalcFunction::Max,
                    vec![
                        CalcValue::Linear(CalcExpression::default()),
                        CalcValue::Linear(expr),
                    ],
                )
                .ok()?
            };
            Some(LengthValue::Calc(intern_calc(val)))
        }
        Dimension::Env(edge, plus) => clamp_px(env.inset(*edge) + *plus, signed),
        Dimension::Region(region, edge, plus) => {
            clamp_px(env.region_inset(*region, *edge) + *plus, signed)
        }
        Dimension::Segment(var, x, y, plus) => {
            let rect = env.segment(*x, *y)?;
            clamp_px(var.of(rect) + *plus, signed)
        }
        Dimension::Viewport(unit, n) => clamp_px(unit.basis(env) * *n / 100.0, signed),
        Dimension::Compare(comp) => {
            if let Some(tree) = comp.node() {
                let calc = node_to_calc(tree, env)?;
                if !calc.reads_basis() {
                    let v = comp.value(env, None)?;
                    return clamp_px(v, signed);
                }
                let val = if signed {
                    calc
                } else {
                    CalcValue::compare(
                        CalcFunction::Max,
                        vec![CalcValue::Linear(CalcExpression::default()), calc],
                    )
                    .ok()?
                };
                Some(LengthValue::Calc(intern_calc(val)))
            } else {
                let sub = comp.resolve_substituted(env)?;
                eval_dimension(&sub, env, signed, intern_calc)
            }
        }
    }
}

fn linear_px(px: f64) -> CalcValue {
    CalcValue::Linear(CalcExpression {
        px,
        fraction: 0.0,
        percent: AuthoredPercentage::from_basis_points(0),
    })
}

fn node_to_calc(node: &Node, env: &Env) -> Option<CalcValue> {
    match node {
        Node::Value(v, Unit::Px) => Some(linear_px(*v)),
        Node::Value(v, Unit::Percent) => Some(CalcValue::Linear(CalcExpression {
            px: 0.0,
            fraction: *v / 100.0,
            percent: AuthoredPercentage::from_basis_points(0),
        })),
        Node::Value(v, Unit::Number) => Some(CalcValue::Number(*v)),
        Node::Value(v, Unit::Viewport(u)) => Some(linear_px(f64::from(u.basis(env)) * *v / 100.0)),
        Node::Value(v, Unit::Rem) => Some(linear_px(f64::from(env.root_font_size) * *v)),
        Node::Env(term) => {
            let px = match *term {
                EnvTerm::Inset(edge) => f64::from(env.inset(edge)),
                EnvTerm::Region(region, edge) => f64::from(env.region_inset(region, edge)),
                EnvTerm::Segment(var, x, y) => f64::from(var.of(env.segment(x, y)?)),
                EnvTerm::TitleBar(var) => f64::from(env.titlebar(var)?),
                EnvTerm::Local(edge) => f64::from(env.root_inset(edge)),
            };
            Some(linear_px(px))
        }
        Node::Sum(children) => {
            let mut iter = children.iter();
            let mut acc = node_to_calc(iter.next()?, env)?;
            for c in iter {
                let rhs = node_to_calc(c, env)?;
                acc = CalcValue::binary(CalcOperator::Add, acc, rhs).ok()?;
            }
            Some(acc)
        }
        Node::Product(children) => {
            let mut iter = children.iter();
            let mut acc = node_to_calc(iter.next()?, env)?;
            for c in iter {
                let rhs = node_to_calc(c, env)?;
                acc = CalcValue::binary(CalcOperator::Multiply, acc, rhs).ok()?;
            }
            Some(acc)
        }
        Node::Negate(inner) => {
            let v = node_to_calc(inner, env)?;
            CalcValue::binary(CalcOperator::Multiply, CalcValue::Number(-1.0), v).ok()
        }
        Node::Invert(inner) => {
            let v = node_to_calc(inner, env)?;
            CalcValue::binary(CalcOperator::Divide, CalcValue::Number(1.0), v).ok()
        }
        Node::Min(children) => {
            let args: Vec<_> = children
                .iter()
                .map(|c| node_to_calc(c, env))
                .collect::<Option<_>>()?;
            CalcValue::compare(CalcFunction::Min, args).ok()
        }
        Node::Max(children) => {
            let args: Vec<_> = children
                .iter()
                .map(|c| node_to_calc(c, env))
                .collect::<Option<_>>()?;
            CalcValue::compare(CalcFunction::Max, args).ok()
        }
        Node::Clamp(c) => {
            let val = node_to_calc(c[1].as_ref()?, env)?;
            match (c[0].as_ref(), c[2].as_ref()) {
                (Some(lo), Some(hi)) => CalcValue::compare(
                    CalcFunction::Clamp,
                    vec![node_to_calc(lo, env)?, val, node_to_calc(hi, env)?],
                )
                .ok(),
                (Some(lo), None) => {
                    CalcValue::compare(CalcFunction::Max, vec![node_to_calc(lo, env)?, val]).ok()
                }
                (None, Some(hi)) => {
                    CalcValue::compare(CalcFunction::Min, vec![val, node_to_calc(hi, env)?]).ok()
                }
                (None, None) => Some(val),
            }
        }
    }
}
